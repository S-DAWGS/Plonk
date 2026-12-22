//! Flat-bottom round pockets in an existing planar face. Use an exact Boolean
//! cylinder, and prove the side/back material with an enlarged guard cylinder.
use super::HolePlacement;
use cad_model::{Body, BooleanOp, Curve, Feature, Profile};
use cad_occt::OcctKernel;
use glam::DVec3;

pub(super) fn feature(place: HolePlacement, diameter: f64, depth: f64) -> Result<Feature, String> {
    let centre = DVec3::from_array(place.centre());
    let inward = DVec3::from_array(place.inward());
    if !centre.is_finite() || !inward.is_finite() || (inward.length() - 1.).abs() > 1e-9
        || !diameter.is_finite() || diameter < 0.001
        || !depth.is_finite() || depth < 0.001
    {
        return Err("Use a planar face and finite positive pocket diameter and depth.".into());
    }
    // Do not extend beyond the face: extra outside volume could otherwise
    // compensate for a void inside the guard and hide a breakout.
    let centre = centre.to_array();
    let normal = inward.to_array();
    let cutter = Body::extrude_profile(Profile {
        normal,
        curves: vec![Curve::Circle { centre, normal, radius: diameter / 2. }],
    }, depth).map_err(str::to_owned)?;
    Ok(Feature::Boolean { op: BooleanOp::Subtract, body: Box::new(cutter) })
}

fn volume(kernel: &OcctKernel, body: &Body) -> Result<f64, String> {
    if body.is_mesh() {
        return Err("Blind round holes need an editable CAD solid.".into());
    }
    let evaluated = kernel.evaluate(body);
    let solid = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
    let facts = &solid.facts;
    if !facts.valid || solid.mesh.checked_print_triangles().is_none() || facts.solids != 1
        || !facts.volume.is_finite() || facts.volume <= 0.
    {
        return Err("Blind round holes need one valid closed solid.".into());
    }
    Ok(facts.volume)
}

fn expected_removal(diameter: f64, depth: f64) -> f64 {
    std::f64::consts::PI * (diameter / 2.).powi(2) * depth
}

fn full_removal(removed: f64, expected: f64) -> bool {
    removed.is_finite() && removed > 0. && expected.is_finite() && expected > 0.
        && (removed - expected).abs() <= expected * 1e-5
}

/// Confirm the centre is still on the actual picked face, not a stale
/// plane or an imaginary area extending beyond a concave face or a hole.
fn on_face(kernel: &OcctKernel, source: &Body, place: HolePlacement) -> bool {
    let Some(area) = place.area else { return false; };
    if area.owner.0 != place.id { return false; }
    let evaluated = kernel.evaluate(source);
    let Ok(solid) = evaluated.as_ref() else { return false; };
    let Some(plane) = solid.mesh.planes.get(area.owner.1.0).copied().flatten() else { return false; };
    let centre = DVec3::from_array(place.centre());
    let normal = DVec3::from_array(plane.normal);
    if (normal - DVec3::from_array(place.plane.normal)).length() > 1e-8
        || (centre - DVec3::from_array(plane.origin)).dot(normal).abs() > 1e-6
    {
        return false;
    }
    let mesh = &solid.mesh.mesh;
    let [u, v] = place.axes;
    mesh.triangles.iter().zip(&mesh.triangle_faces).any(|(triangle, face)| {
        if *face != area.owner.1 { return false; }
        let [a, b, c] = triangle.map(|index| mesh.vertices[index]);
        let (ab, ac, ap) = ([b[u] - a[u], b[v] - a[v]], [c[u] - a[u], c[v] - a[v]],
            [centre[u] - a[u], centre[v] - a[v]]);
        let cross = |p: [f64; 2], q: [f64; 2]| p[0] * q[1] - p[1] * q[0];
        let area = cross(ab, ac);
        if area.abs() < 1e-12 { return false; }
        let (b, c) = (cross(ap, ac) / area, cross(ab, ap) / area);
        b >= -1e-9 && c >= -1e-9 && b + c <= 1. + 1e-9
    })
}

pub(super) fn validate(
    kernel: &OcctKernel, source: &Body, candidate: &Body, place: HolePlacement,
    diameter: f64, depth: f64, allowance: f64,
) -> Result<(), String> {
    if !allowance.is_finite() || allowance < 0.001 {
        return Err("Use a positive material allowance around and behind the pocket.".into());
    }
    let before = volume(kernel, source)?;
    if !on_face(kernel, source, place) {
        return Err("The centre must be on the picked planar face. Pick the face again or move the centre.".into());
    }
    // The larger guard extends radially and deeper than the final pocket.
    // If any of that cylinder falls outside material, it cannot remove its
    // full volume: refuse side/back breakout, cavities and off-edge pockets.
    let guard_d = diameter + 2. * allowance;
    let guard_depth = depth + allowance;
    let guard = feature(place, guard_d, guard_depth)?;
    let guarded = source.drawn().with_feature(guard).map_err(str::to_owned)?;
    let enough = volume(kernel, &guarded).is_ok_and(|after| {
        full_removal(before - after, expected_removal(guard_d, guard_depth))
    });
    if !enough {
        return Err("Not enough material beside or behind the blind hole. Move it, or reduce diameter, depth or allowance.".into());
    }
    let after = volume(kernel, candidate)?;
    if !full_removal(before - after, expected_removal(diameter, depth)) {
        return Err("The cut did not make the full blind round hole.".into());
    }
    Ok(())
}
