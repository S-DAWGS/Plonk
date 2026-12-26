//! The GRIDHAUS drawer cell, in millimetres. Front is -Y and up is +Z.
use cad_model::{
    AnimationKey, AnimationPose, Body, BooleanOp, Curve, Document, Feature, Point, Profile,
};

pub type Part = (String, Body, Vec<AnimationKey>);
const MARKER: &str = "generator gridhaus-drawer-v1";

fn prism(points: &[Point], normal: Point, distance: f64) -> Body {
    let curves = (0..points.len())
        .map(|i| Curve::Line {
            a: points[i],
            b: points[(i + 1) % points.len()],
        })
        .collect();
    Body::extrude_profile(Profile { curves, normal }, distance).unwrap()
}

fn rounded(
    origin: Point,
    u: Point,
    v: Point,
    normal: Point,
    w: f64,
    h: f64,
    r: f64,
    depth: f64,
) -> Body {
    let point = |a: f64, b: f64| [0, 1, 2].map(|i| origin[i] + a * u[i] + b * v[i]);
    let line = |a, b| Curve::Line { a, b };
    let arc = |c, a, b| Curve::Arc {
        centre: c,
        normal,
        start: a,
        end: b,
    };
    let curves = vec![
        line(point(r, 0.), point(w - r, 0.)),
        arc(point(w - r, r), point(w - r, 0.), point(w, r)),
        line(point(w, r), point(w, h - r)),
        arc(point(w - r, h - r), point(w, h - r), point(w - r, h)),
        line(point(w - r, h), point(r, h)),
        arc(point(r, h - r), point(r, h), point(0., h - r)),
        line(point(0., h - r), point(0., r)),
        arc(point(r, r), point(0., r), point(r, 0.)),
    ];
    Body::extrude_profile(Profile { curves, normal }, depth).unwrap()
}

fn circle(centre: Point, normal: Point, radius: f64, depth: f64) -> Body {
    Body::extrude_profile(
        Profile {
            curves: vec![Curve::Circle {
                centre,
                normal,
                radius,
            }],
            normal,
        },
        depth,
    )
    .unwrap()
}

fn combine(body: Body, op: BooleanOp, tool: Body) -> Body {
    body.with_feature(Feature::Boolean {
        op,
        body: Box::new(tool),
    })
    .unwrap()
}

fn xz(origin: Point, w: f64, h: f64, radius: f64, depth: f64) -> Body {
    rounded(
        origin,
        [1., 0., 0.],
        [0., 0., 1.],
        [0., -1., 0.],
        w,
        h,
        radius,
        -depth,
    )
}

fn xy(origin: Point, w: f64, d: f64, radius: f64, height: f64) -> Body {
    rounded(
        origin,
        [1., 0., 0.],
        [0., 1., 0.],
        [0., 0., 1.],
        w,
        d,
        radius,
        height,
    )
}

// Rail cross-section in the XZ plane. The enlarged version cuts the drawer groove.
fn rail(w: f64, right: bool, z: f64, y: f64, length: f64, clearance: f64) -> Body {
    let x = |v: f64| if right { w - v } else { v };
    let base = 6. - 0.1 - clearance;
    let tip = 9.5 + clearance;
    let half_base = 5.5 + clearance;
    let half_tip = 2. + clearance;
    prism(
        &[
            [x(base), y, z - half_base],
            [x(tip), y, z - half_tip],
            [x(tip), y, z + half_tip],
            [x(base), y, z + half_base],
        ],
        [0., -1., 0.],
        -length,
    )
}

#[derive(Clone, Copy, Debug)]
pub struct Sizes {
    pub w: f64,
    pub h: f64,
    pub d: f64,
    pub count: usize,
    /// 0 scoop, 1 bar, 2 none.
    pub pull: usize,
    pub open: f64,
    /// Matching blind ports on the top and bottom for stacked cells.
    pub stack_ports: bool,
    pub magnet_diameter: f64,
    pub magnet_depth: f64,
}

pub fn is_gridhaus(doc: &Document) -> bool {
    doc.params().iter().any(|line| line == MARKER)
}

/// The pull is part of the drawer solid. Its front lies ahead of the overlay.
pub fn brass_limit(doc: &Document, id: cad_model::BodyId) -> Option<f32> {
    let params = crate::params::Params::read(doc);
    if params.value("pull")? != 1. || !doc.body_info(id).name.starts_with("GRIDHAUS drawer ") {
        return None;
    }
    let body = &doc.bodies()[doc.index_of(id)?];
    Some((body.origin()[1] - 12.3) as f32)
}

pub fn parts(s: Sizes) -> Vec<Part> {
    let Sizes {
        w,
        h,
        d,
        count,
        pull,
        open,
        stack_ports,
        magnet_diameter, magnet_depth,
    } = s;
    let slot = (h - 12.) / count as f64;
    let mut carcass = xz([0., 0., 0.], w, h, 3., d);
    carcass = combine(
        carcass,
        BooleanOp::Subtract,
        xz([6., -1., 6.], w - 12., h - 12., 3., d - 5.),
    );
    // Round the back-to-wall seam inside the cell, then soften the exposed rims.
    let contour = |x: f64, y: f64, z: f64, width: f64, height: f64| {
        let shape = xz([x, y, z], width, height, 3., 1.);
        shape
            .profile()
            .unwrap()
            .0
            .curves
            .iter()
            .map(|c| [c.at(0.), c.at(1.), c.at(0.5)])
            .collect::<Vec<_>>()
    };
    carcass = carcass
        .with_feature(Feature::Round {
            edges: contour(6., d - 6., 6., w - 12., h - 12.),
            size: 3.,
            bevel: false,
        })
        .unwrap();
    let mut rims = contour(0., 0., 0., w, h);
    rims.extend(contour(0., d, 0., w, h));
    rims.extend(contour(6., 0., 6., w - 12., h - 12.));
    carcass = carcass
        .with_feature(Feature::Round {
            edges: rims,
            size: 0.6,
            bevel: false,
        })
        .unwrap();
    // Blind magnet ports. Bounded dimensions retain at least 1 mm of the
    // nominal 6 mm wall, even at the deepest supported pocket.
    for row in 0..(h / 80.).round() as usize {
        let z = row as f64 * 80. + 40.;
        for y in [24., d - 24.] {
            for (x, normal) in [(-0.1, [1., 0., 0.]), (w + 0.1, [-1., 0., 0.])] {
                carcass = combine(
                    carcass,
                    BooleanOp::Subtract,
                    circle([x, y, z], normal, magnet_diameter / 2., magnet_depth + 0.1),
                );
            }
        }
    }
    // Optional top/bottom ports share the existing diameter, depth and
    // front/back pitch. One column per 120 mm cell, centered away from
    // side walls and rails; the supported depths stay within the wall.
    if stack_ports {
        for column in 0..(w / 120.).round() as usize {
            let x = column as f64 * 120. + 60.;
            for y in [24., d - 24.] {
                for (z, normal) in [(-0.1, [0., 0., 1.]), (h + 0.1, [0., 0., -1.])] {
                    carcass = combine(carcass, BooleanOp::Subtract, circle([x, y, z], normal, magnet_diameter / 2., magnet_depth + 0.1));
                }
            }
        }
    }
    for i in 0..count {
        let z = 6. + i as f64 * slot + 12.;
        for right in [false, true] {
            carcass = combine(
                carcass,
                BooleanOp::Union,
                rail(w, right, z, 8., d - 20., 0.),
            );
        }
    }
    let mut result = vec![("GRIDHAUS carcass".into(), carcass, vec![])];
    for i in 0..count {
        let bottom = 6. + i as f64 * slot;
        let z = bottom + 3.;
        let top = bottom + slot - 3.;
        let shift = -0.67 * d * open;
        let mut drawer = xy([8.2, 0.25 + shift, z], w - 16.4, d - 8.25, 3., top - z);
        drawer = combine(
            drawer,
            BooleanOp::Subtract,
            xy(
                [11.4, 3.45 + shift, z + 2.4],
                w - 22.8,
                d - 14.65,
                1.0,
                top - z,
            ),
        );
        for right in [false, true] {
            drawer = combine(
                drawer,
                BooleanOp::Subtract,
                rail(w, right, bottom + 12., 0.1 + shift, d - 7.7, 0.3),
            );
        }
        // A 12 mm overlay with 2 mm reveal around the cell or drawer bay.
        let face_bottom = if i == 0 {
            2.
        } else {
            6. + i as f64 * slot + 2.
        };
        let face_top = if i + 1 == count {
            h - 2.
        } else {
            6. + (i + 1) as f64 * slot - 2.
        };
        let mut front = xz(
            [2., -12. + shift, face_bottom],
            w - 4.,
            face_top - face_bottom,
            3.,
            12.5,
        );
        let (outline, _) = front.profile().unwrap();
        let edges = outline
            .curves
            .iter()
            .map(|c| [c.at(0.), c.at(1.), c.at(0.5)])
            .collect();
        front = front
            .with_feature(Feature::Round {
                edges,
                size: 3.,
                bevel: false,
            })
            .unwrap();
        drawer = combine(drawer, BooleanOp::Union, front);
        if pull == 0 {
            // A shallow circular scoop breaks the upper edge of the overlay.
            drawer = combine(
                drawer,
                BooleanOp::Subtract,
                circle(
                    [w / 2., -12.1 + shift, face_top + 2.],
                    [0., 1., 0.],
                    14.,
                    5.1,
                ),
            );
        } else if pull == 1 {
            let mid = (face_bottom + face_top) / 2.;
            for x in [w / 2. - 48., w / 2. + 48.] {
                drawer = combine(
                    drawer,
                    BooleanOp::Union,
                    circle([x, -11.9 + shift, mid], [0., -1., 0.], 3., 20.5),
                );
            }
            drawer = combine(
                drawer,
                BooleanOp::Union,
                circle([w / 2. - 55., -32. + shift, mid], [1., 0., 0.], 3., 110.),
            );
        }
        // Sample smoothstep at 125 ms intervals for a one-second out and back.
        let travel = 0.67 * d;
        let keys = (0..=16)
            .map(|n| {
                let t = if n <= 8 {
                    n as f64 / 8.
                } else {
                    (16 - n) as f64 / 8.
                };
                let eased = t * t * (3. - 2. * t);
                AnimationKey {
                    time_ms: n * 125,
                    pose: AnimationPose {
                        offset: [0., -travel * eased - shift, 0.],
                        angles: [0.; 3],
                    },
                }
            })
            .collect();
        result.push((format!("GRIDHAUS drawer {}", i + 1), drawer, keys));
    }
    result
}

pub fn sizes(params: &crate::params::Params) -> Result<Sizes, String> {
    let value = |name| {
        params
            .value(name)
            .ok_or_else(|| format!("Missing GRIDHAUS parameter {name}"))
    };
    let stack_ports = params.value("stack_ports").unwrap_or(0.);
    let s = Sizes {
        w: value("width")?,
        h: value("height")?,
        d: value("depth")?,
        count: value("drawers")? as usize,
        pull: value("pull")? as usize,
        open: value("open")?,
        stack_ports: stack_ports == 1.,
        magnet_diameter: params.value("magnet_diameter").unwrap_or(6.3),
        magnet_depth: params.value("magnet_depth").unwrap_or(4.2),
    };
    if ![120., 240., 360., 480.].contains(&s.w)
        || ![80., 160., 240.].contains(&s.h)
        || !(100. ..=400.).contains(&s.d)
        || !(1..=3).contains(&s.count)
        || params.value("drawers") != Some(s.count as f64)
        || params.value("pull") != Some(s.pull as f64)
        || s.pull > 2
        || !(0. ..=1.).contains(&s.open)
        || ![0., 1.].contains(&stack_ports)
        || !(5.8..=7.0).contains(&s.magnet_diameter)
        || !(3.0..=5.0).contains(&s.magnet_depth)
    {
        return Err("GRIDHAUS sizes are outside the supported range".into());
    }
    Ok(s)
}

/// The same exact, ordered slots must be used by the synchronous generator,
/// background worker and the application of its result. Prefix-like names are
/// user bodies, not template members; duplicate or missing slots are unsafe.
pub(crate) fn template_ids(doc: &Document) -> Result<Vec<cad_model::BodyId>, String> {
    const NAMES: [&str; 4] = ["GRIDHAUS carcass", "GRIDHAUS drawer 1", "GRIDHAUS drawer 2", "GRIDHAUS drawer 3"];
    let missing = || "A GRIDHAUS part is missing, renamed, or duplicated. Restore one of each original part name before resizing.".to_owned();
    let count = crate::params::Params::read(doc).value("drawers")
        .filter(|count| [1., 2., 3.].contains(count))
        .ok_or_else(missing)? as usize;
    let mut slots = [None; 4];
    for id in doc.ids() {
        let name = doc.body_info(id).name;
        if let Some(slot) = NAMES.iter().position(|expected| *expected == name) {
            if slot > count || slots[slot].replace(id).is_some() {
                return Err(missing());
            }
        }
    }
    slots[..=count].iter().copied().collect::<Option<Vec<_>>>().ok_or_else(missing)
}

/// Hardware report for the current canonical carcass, only when its actual
/// stored recipe is the one these committed parameters generate. No geometry
/// rebuild, and no promise about press-fit, polarity or magnet strength.
pub fn magnet_report(doc: &Document) -> Result<String, String> {
    let params = crate::params::Params::read(doc);
    let s = sizes(&params)?;
    let ids = template_ids(doc)?;
    let carcass = &doc.bodies()[doc.index_of(ids[0]).ok_or("Missing GRIDHAUS carcass.")?];
    let expected = parts(s);
    if carcass != &expected[0].1 {
        return Err("The carcass has changed outside the template. Its current pocket layout cannot be verified from these parameters.".into());
    }
    let side = (s.h / 80.).round() as usize * 4;
    let stack = if s.stack_ports { (s.w / 120.).round() as usize * 4 } else { 0 };
    let total = side + stack;
    Ok(format!("GRIDHAUS carcass magnet pockets\nCell: {} × {} × {} mm\nSide sockets: {side}\nTop/bottom sockets: {stack}\nTotal sockets: {total}\nPocket diameter: {:.1} mm\nBlind depth: {:.1} mm\nMagnets if filling one per socket: {total}\nVerify printed fit and magnet polarity separately.",
        s.w, s.h, s.d, s.magnet_diameter, s.magnet_depth))
}

fn opening_delta(params: &crate::params::Params, current: &crate::params::Params, s: Sizes) -> Option<f64> {
    let mut same = current.clone();
    same.set_ui("open", s.open);
    (same.lines() == params.lines()).then(|| -0.67 * s.d * (s.open - current.value("open").unwrap_or(0.)))
}

/// Build only the rigid opening change; callers decide how to move validated solids.
fn opened_parts(
    doc: &Document,
    ids: &[cad_model::BodyId],
    delta: f64,
    mut translate: impl FnMut(&Body, Point) -> Result<Body, String>,
) -> Result<Vec<Part>, String> {
    let mut assembly = Vec::new();
    for &id in ids {
        let body = &doc.bodies()[doc.index_of(id).unwrap()];
        let label = doc.body_info(id).name;
        let mut keys = doc.animation().keys(id).to_vec();
        let body = if label.starts_with("GRIDHAUS drawer ") {
            for key in &mut keys {
                key.pose.offset[1] -= delta;
            }
            translate(body, [0., delta, 0.])?
        } else {
            body.clone()
        };
        assembly.push((label, body, keys));
    }
    Ok(assembly)
}

/// The gallery and size workers already validated these exact recipes. A pure
/// drawer translation can move their prepared meshes without rebuilding solids.
/// Any missing/mismatched source falls back to the normal background kernel.
pub fn cached_open(
    params: &crate::params::Params,
    doc: &Document,
    cache: &crate::template_meshes::TemplateMeshes,
) -> Option<(Vec<Part>, crate::template_meshes::Prepared)> {
    let s = sizes(params).ok()?;
    let current = crate::params::Params::read(doc);
    sizes(&current).ok()?;
    let delta = opening_delta(params, &current, s)?;
    if !delta.is_finite() { return None; }
    let ids = template_ids(doc).ok()?;
    let mut prepared = Vec::new();
    let assembly = opened_parts(doc, &ids, delta, |body, shift| {
        let mut mesh = cache.cached(body).ok_or("Source mesh is not ready")?.clone();
        let translation = crate::engine_setting::CheckedTranslation::new(shift)?;
        let moved = translation.body(body)?;
        let mut lower = [f64::INFINITY; 3];
        let mut upper = [f64::NEG_INFINITY; 3];
        for point in &mut mesh.vertices {
            for i in 0..3 {
                lower[i] = lower[i].min(point[i]);
                upper[i] = upper[i].max(point[i]);
            }
            *point = translation.point(*point)?;
        }
        translation.bounds(lower, upper)?;
        prepared.push((moved.clone(), mesh));
        Ok(moved)
    }).ok()?;
    Some((assembly, prepared))
}

pub fn rebuild(
    params: &crate::params::Params,
    doc: &mut Document,
    kernel: &crate::engine_setting::Kernel,
    name: &str,
) -> Result<(), String> {
    rebuild_with_verified(params, doc, kernel, name, &[])
}

/// Rebuild as usual except for a part that is unchanged in this document and
/// exactly matches a recipe already validated by the prepared-mesh cache.
pub(crate) fn rebuild_with_verified(
    params: &crate::params::Params,
    doc: &mut Document,
    kernel: &crate::engine_setting::Kernel,
    name: &str,
    verified: &[Body],
) -> Result<(), String> {
    let s = sizes(params)?;
    let ids = template_ids(doc)?;
    // Opening is a rigid translation. Keep the carcass and its cached mesh intact.
    let current = crate::params::Params::read(doc);
    if let Some(delta) = opening_delta(params, &current, s) {
        let assembly = opened_parts(doc, &ids, delta, |body, shift| kernel.translated(body, shift))?;
        doc.change_template_assembly(params.lines(), &ids, assembly).map_err(str::to_owned)?;
        doc.name_last_step(name);
        return Ok(());
    }
    let parts = parts(s);
    for (i, (name, body, _)) in parts.iter().enumerate() {
        let unchanged = ids.get(i).and_then(|id| doc.index_of(*id))
            .is_some_and(|index| &doc.bodies()[index] == body);
        if unchanged && verified.contains(body) {
            continue;
        }
        kernel
            .evaluate(body)
            .as_ref()
            .as_ref()
            .map_err(|e| format!("{name}: {e}"))?;
    }
    doc.change_template_assembly(params.lines(), &ids, parts)
        .map_err(str::to_owned)?;
    doc.name_last_step(name);
    Ok(())
}

#[cfg(test)]
pub fn template() -> Document {
    let p = parts(Sizes {
        w: 120.,
        h: 80.,
        d: 200.,
        count: 1,
        pull: 0,
        open: 0.,
        stack_ports: false,
        magnet_diameter: 6.3, magnet_depth: 4.2,
    });
    let mut doc = Document::from_bodies(p.iter().map(|(_, body, _)| body.clone()).collect());
    let ids: Vec<_> = doc.ids().collect();
    for ((name, _, keys), id) in p.into_iter().zip(ids) {
        let mut info = doc.body_info(id);
        info.name = name;
        doc.set_body_info(id, info);
        for key in keys {
            doc.animation_mut().set(id, key).unwrap();
        }
    }
    doc.set_params(vec![
        "template | GRIDHAUS drawer cell | Modular PETG cell with sliding drawers. Click a drawer or use Open all to preview its slide.".into(),
        "value width 120".into(), "value height 80".into(), "value depth 200".into(),
        "value drawers 1".into(), "value pull 0".into(), "value open 0".into(),
        "value stack_ports 0".into(),
        "value magnet_diameter 6.3".into(), "value magnet_depth 4.2".into(),
        "ui width 120 480 120 mm 120 | Width | Cell width in 120 mm units".into(),
        "ui height 80 240 80 mm 80 | Height | Cell height in 80 mm units".into(),
        "ui depth 100 400 1 mm 200 | Depth | Overall carcass depth".into(),
        "ui drawers 1 3 1 x 1 | Drawer count | Number of stacked drawers".into(),
        "ui pull 0 2 1 x 0 | Pull type | 0 scoop, 1 bar, 2 none".into(),
        "ui open 0 1 0.01 x 0 | Open amount | Fraction of the 67 percent travel".into(),
        "ui stack_ports 0 1 1 x 0 | Stack magnet ports | Add matching blind top and bottom sockets".into(),
        "ui magnet_diameter 5.8 7 0.1 mm 6.3 | Magnet pocket diameter | Shared side and stack pocket diameter; test your printed fit".into(),
        "ui magnet_depth 3 5 0.1 mm 4.2 | Magnet pocket depth | Shared blind depth; retains at least 1 mm of nominal wall".into(),
        MARKER.into(),
    ]);
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gridhaus_scene_matches_generator_and_round_trips() {
        let doc = template();
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let loaded = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert!(is_gridhaus(&loaded));
        assert_eq!(loaded.bodies(), doc.bodies());
        assert_eq!(loaded.animation(), doc.animation());
        assert_eq!(loaded.bodies().len(), 2);
        assert_eq!(loaded.animation().keys(loaded.id_at(1).unwrap()).len(), 17);
        assert_eq!(
            bytes,
            include_bytes!("../../../templates/gridhaus-drawer.cadscene")
        );
    }

    #[test]
    fn gridhaus_resize_undo_and_animation() {
        let mut doc = template();
        let original = doc.bodies().to_vec();
        let animation = doc.animation().clone();
        let mut p = crate::params::Params::read(&doc);
        p.set_ui("drawers", 3.);
        p.set_ui("width", 240.);
        p.set_ui("pull", 1.);
        p.set_ui("open", 0.5);
        rebuild(
            &p,
            &mut doc,
            &crate::engine_setting::Kernel::default(),
            "Resize cell",
        )
        .unwrap();
        assert_eq!(doc.bodies().len(), 4);
        assert!(doc.undo());
        assert_eq!(doc.bodies(), original);
        assert_eq!(doc.animation(), &animation);
        assert!(doc.redo());
        assert_eq!(doc.bodies().len(), 4);
        let mut p = crate::params::Params::read(&doc);
        p.set_ui("drawers", 1.);
        rebuild(
            &p,
            &mut doc,
            &crate::engine_setting::Kernel::default(),
            "Resize cell",
        )
        .unwrap();
        assert_eq!(doc.bodies().len(), 2);
        assert!(doc.undo());
        assert_eq!(doc.bodies().len(), 4);
    }

    #[test]
    fn stack_magnet_ports_are_actual_blind_matching_top_bottom_holes() {
        use cad_model::Surface;
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = crate::engine_setting::Kernel::with_engine(engine);
            for width in [120., 240.] {
                let off = Sizes { w: width, h: 80., d: 200., count: 1, pull: 0, open: 0., stack_ports: false, magnet_diameter: 6.3, magnet_depth: 4.2 };
                let without = parts(off);
                let with = parts(Sizes { stack_ports: true, ..off });
                assert_eq!(without[1], with[1], "drawer and animation must not change");
                let old = kernel.evaluate(&without[0].1);
                let new = kernel.evaluate(&with[0].1);
                let old = old.as_ref().as_ref().unwrap();
                let new = new.as_ref().as_ref().unwrap();
                let old_doc = Document::from_bodies(vec![without[0].1.clone()]);
                let carcass = Document::from_bodies(vec![with[0].1.clone()]);
                let old_stl = cad_io::prepare_stl(&old_doc, &kernel).map(|(_, check)| check.triangles);
                let old_3mf = cad_io::write_3mf(&old_doc, &kernel).map(|file| file.triangles);
                let new_stl = cad_io::prepare_stl(&carcass, &kernel).map(|(_, check)| check.triangles);
                let new_3mf = cad_io::write_3mf(&carcass, &kernel).map(|file| file.triangles);
                eprintln!("{engine:?} width={width} old manifold={} edges={}/{}/{} STL={old_stl:?} 3MF={old_3mf:?}; new manifold={} edges={}/{}/{} STL={new_stl:?} 3MF={new_3mf:?}", old.mesh.manifold, old.mesh.unmatched_edges, old.mesh.overused_edges, old.mesh.collapsed_edges, new.mesh.manifold, new.mesh.unmatched_edges, new.mesh.overused_edges, new.mesh.collapsed_edges);
                assert!(old.facts.valid && new.facts.valid);
                // This fixture already has four collapsed tessellation seam
                // edges in both engines. The option may not introduce more;
                // independent checked serialization must succeed for both.
                assert_eq!((new.mesh.manifold, new.mesh.unmatched_edges, new.mesh.overused_edges, new.mesh.collapsed_edges),
                    (old.mesh.manifold, old.mesh.unmatched_edges, old.mesh.overused_edges, old.mesh.collapsed_edges));
                assert!(old_stl.is_ok() && old_3mf.is_ok());
                assert!(new_stl.is_ok() && new_3mf.is_ok(), "{engine:?} width={width} actual export failed: {new_stl:?} {new_3mf:?}");
                assert_eq!(new.facts.lower, old.facts.lower);
                assert_eq!(new.facts.upper, old.facts.upper);
                let count = (width / 120.) as usize * 4;
                let expected = count as f64 * std::f64::consts::PI * 3.15f64.powi(2) * 4.2;
                assert!((old.facts.volume - new.facts.volume - expected).abs() < 1e-5, "{engine:?} width={width} removed={}", old.facts.volume - new.facts.volume);
                let mut cylinders = new.facts.cylinders.iter().filter(|c| (c.radius - 3.15).abs() < 1e-6 && c.dz.abs() > 0.99).collect::<Vec<_>>();
                assert_eq!(cylinders.len(), count);
                for column in 0..(width / 120.) as usize {
                    let x = column as f64 * 120. + 60.;
                    for y in [24., 176.] {
                        let matching = cylinders.iter().filter(|c| (c.x - x).abs() < 1e-6 && (c.y - y).abs() < 1e-6).count();
                        assert_eq!(matching, 2);
                        cylinders.retain(|c| (c.x - x).abs() >= 1e-6 || (c.y - y).abs() >= 1e-6);
                    }
                }
                assert!(cylinders.is_empty());
                // Measure the actual face tessellation. Each top/bottom
                // cylindrical wall ends within the solid, not at the cavity.
                let mesh = &new.mesh.mesh;
                let mut bottom = 0; let mut top = 0;
                for (face, surface) in mesh.faces.iter().enumerate() {
                    if !matches!(surface, Surface::Cylinder { radius } if (radius - 3.15).abs() < 1e-6) { continue; }
                    let z = mesh.triangles.iter().zip(&mesh.triangle_faces).filter(|(_, f)| f.0 == face)
                        .flat_map(|(t, _)| t.iter().map(|&i| mesh.vertices[i][2]));
                    let (low, high) = z.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), z| (lo.min(z), hi.max(z)));
                    if low.abs() < 1e-6 && (high - 4.2).abs() < 1e-6 { bottom += 1; }
                    if (low - 75.8).abs() < 1e-6 && (high - 80.).abs() < 1e-6 { top += 1; }
                }
                assert_eq!((bottom, top), (count / 2, count / 2), "{engine:?} depth of real holes");
            }
        }
    }

    #[test]
    fn adjustable_magnet_pockets_preserve_wall_and_full_actual_blind_geometry() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = crate::engine_setting::Kernel::with_engine(engine);
            let sizes = Sizes { w: 120., h: 80., d: 200., count: 1, pull: 0, open: 0., stack_ports: true, magnet_diameter: 6.3, magnet_depth: 4.2 };
            let default = parts(sizes);
            let base = kernel.evaluate(&default[0].1);
            let before = &base.as_ref().as_ref().unwrap().facts;
            for (diameter, depth) in [(6.1_f64,3.2_f64), (7.0,5.0)] {
                let configured = parts(Sizes { magnet_diameter: diameter, magnet_depth: depth, ..sizes });
                assert_eq!(configured[1], default[1], "drawer and animation unaffected");
                let evaluated = kernel.evaluate(&configured[0].1);
                let result = evaluated.as_ref().as_ref().unwrap();
                assert!(result.facts.valid && result.mesh.checked_print_triangles().is_some());
                assert_eq!((result.facts.lower, result.facts.upper), (before.lower, before.upper));
                let expected = 8. * std::f64::consts::PI * (3.15_f64.powi(2)*4.2 - (diameter/2.).powi(2)*depth);
                assert!((result.facts.volume - before.volume - expected).abs() < 1e-5, "{engine:?} {diameter}×{depth}");
                // Eight cylindrical walls at the requested radius: each blind
                // pocket terminates at its actual depth, with material behind.
                let mesh = &result.mesh.mesh;
                let mut side = 0; let mut stack = 0;
                for (face, surface) in mesh.faces.iter().enumerate() {
                    if !matches!(surface, cad_model::Surface::Cylinder { radius } if (radius-diameter/2.).abs()<1e-6) { continue; }
                    let (mut low,mut high) = ([f64::INFINITY;3],[f64::NEG_INFINITY;3]);
                    for point in mesh.triangles.iter().zip(&mesh.triangle_faces).filter(|(_,f)| f.0==face).flat_map(|(t,_)| t.iter().map(|&i| mesh.vertices[i])) {
                        for axis in 0..3 { low[axis]=low[axis].min(point[axis]); high[axis]=high[axis].max(point[axis]); }
                    }
                    let blind = |axis:usize,end:f64| (low[axis].abs()<1e-6 && (high[axis]-depth).abs()<1e-6)
                        || ((low[axis]-(end-depth)).abs()<1e-6 && (high[axis]-end).abs()<1e-6);
                    if blind(0,120.) { side+=1; }
                    if blind(2,80.) { stack+=1; }
                }
                assert_eq!((side,stack),(4,4), "{engine:?} {diameter}×{depth}");
                let doc = Document::from_bodies(vec![configured[0].1.clone()]);
                assert!(cad_io::prepare_stl(&doc, &kernel).is_ok() && cad_io::write_3mf(&doc, &kernel).is_ok());
            }
        }
    }

    #[test]
    fn opening_reuses_solids_and_preserves_export_bounds() {
        let kernel = crate::engine_setting::Kernel::default();
        let mut doc = template();
        let drawer = &doc.bodies()[1];
        let before = kernel.evaluate(drawer);
        let before = before.as_ref().as_ref().unwrap().facts.clone();
        let cuts = kernel.booleans();
        let mut params = crate::params::Params::read(&doc);
        params.set_ui("open", 0.5);
        params.commit(&mut doc, &kernel, "Open drawer").unwrap();
        let after = kernel.evaluate(&doc.bodies()[1]);
        let after = &after.as_ref().as_ref().unwrap().facts;
        assert_eq!(kernel.booleans(), cuts);
        assert!((after.volume - before.volume).abs() < 1e-6);
        assert!((after.lower[1] - before.lower[1] + 67.).abs() < 1e-6);
        assert!((after.upper[1] - before.upper[1] + 67.).abs() < 1e-6);
        assert!(doc.undo());
        assert!(doc.redo());
    }

    #[test]
    fn boundary_sizes_and_pull_styles_build() {
        let kernel = crate::engine_setting::Kernel::default();
        for sizes in [
            Sizes {
                w: 120.,
                h: 80.,
                d: 100.,
                count: 3,
                pull: 0,
                open: 1.,
                stack_ports: false,
                magnet_diameter: 6.3, magnet_depth: 4.2,
            },
            Sizes {
                w: 120.,
                h: 80.,
                d: 100.,
                count: 3,
                pull: 1,
                open: 0.,
                stack_ports: false,
                magnet_diameter: 6.3, magnet_depth: 4.2,
            },
            Sizes {
                w: 480.,
                h: 240.,
                d: 400.,
                count: 3,
                pull: 2,
                open: 1.,
                stack_ports: false,
                magnet_diameter: 6.3, magnet_depth: 4.2,
            },
        ] {
            let assembly = parts(sizes);
            assert_eq!(assembly.len(), sizes.count + 1);
            for (name, body, keys) in assembly {
                let evaluated = kernel.evaluate(&body);
                let solid = evaluated
                    .as_ref()
                    .as_ref()
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
                assert!(solid.facts.volume > 0.);
                if !keys.is_empty() {
                    assert_eq!(keys.first().unwrap().time_ms, 0);
                    assert_eq!(keys.last().unwrap().time_ms, 2000);
                    assert!(
                        (keys[8].pose.offset[1] - keys[0].pose.offset[1] + 0.67 * sizes.d).abs()
                            < 1e-9
                    );
                }
            }
        }
    }

    #[test]
    #[ignore]
    fn write_gridhaus_template() {
        let mut bytes = Vec::new();
        cad_io::encode(&template(), &mut bytes).unwrap();
        std::fs::write(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../templates/gridhaus-drawer.cadscene"
            ),
            bytes,
        )
        .unwrap();
    }
}
