#![allow(clippy::field_reassign_with_default)] // tests set one field after Default for readability
use super::curve_edits::crossings;
use super::*;
use crate::camera::{project_bodies, Camera};

fn cursor(view: View, p: [f64; 3]) -> [f32; 2] {
    let [x, y, _] = view.project(p);
    [x, y]
}

#[test]
fn pipe_clicks_choose_an_open_sketch_without_editing_until_apply() {
    let mut doc = Document::default();
    let line = |y, len| Curve::Line { a: [0., y, 0.], b: [len, y, 0.] };
    doc.load_sketch(vec![line(0., 20.)], None);
    doc.load_sketch(vec![line(14., 30.)], None);
    let hidden = doc.load_sketch(vec![line(-16., 10.)], None);
    let mut info = doc.sketch_info(hidden);
    info.visible = false;
    doc.set_sketch_info(hidden, info);
    let locked = doc.load_sketch(vec![line(28., 10.)], None);
    let layer = doc.add_layer("Locked path");
    doc.layer_mut(layer).unwrap().locked = true;
    let mut info = doc.sketch_info(locked);
    info.layer = layer;
    doc.set_sketch_info(locked, info);
    doc.load_sketch(vec![Curve::Circle { centre: [28., -20., 0.], normal: [0., 0., 1.], radius: 4. }], None);
    let before = doc.curves().to_vec();
    let mut model = Modeling::default();
    let kernel = Kernel::default();
    let camera = Camera {
        yaw: 0.,
        pitch: std::f32::consts::FRAC_PI_2,
        focus: Some(([15., 4., 0.], 30.)),
        ..Camera::default()
    };
    let view = View::new(doc.bodies(), &camera, 1.25);
    let blank = Projection::default();
    model.profile_solid(ShapeKind::Pipe);
    let click = |model: &mut Modeling, doc: &mut Document, at| {
        let pos = cursor(view, at);
        model.hover(pos, view, &blank, doc, &kernel, [1000., 800.], 9.);
        model.press(pos, view, &blank, doc, &kernel);
    };
    let volume = |model: &Modeling, doc: &Document| {
        let body = model.shape_tool.as_ref().unwrap().candidate(doc).unwrap().unwrap();
        let solid = kernel.evaluate(&body);
        let facts = &solid.as_ref().as_ref().unwrap().facts;
        assert!(facts.valid && facts.solids == 1);
        facts.volume
    };
    click(&mut model, &mut doc, [5., 0., 0.]);
    let ring = std::f64::consts::PI * (4_f64.powi(2) - 3_f64.powi(2));
    assert!((volume(&model, &doc) - 20. * ring).abs() < 1e-5);
    // Clicking invalid paths must not replace the selected path.
    for p in [[5., -16., 0.], [5., 28., 0.], [32., -20., 0.]] {
        click(&mut model, &mut doc, p);
        assert!((volume(&model, &doc) - 20. * ring).abs() < 1e-5);
    }
    click(&mut model, &mut doc, [15., 14., 0.]);
    assert!((volume(&model, &doc) - 30. * ring).abs() < 1e-5);
    assert!(doc.bodies().is_empty());
    assert_eq!(doc.curves(), before.as_slice());
    assert_eq!(doc.history_depth(), 0);

    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))),
        events: vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            assert!(model.controls(ui, &mut doc, &kernel).is_none());
        });
    });
    assert_eq!(doc.bodies().len(), 1);
    assert_eq!(doc.history_depth(), 1);
    assert_eq!(doc.curves(), before.as_slice());
    assert!(doc.undo());
    assert!(doc.bodies().is_empty());
    assert_eq!(doc.curves(), before.as_slice());
}

#[test]
fn pipe_custom_centreline_radius_fits_tight_corner_without_changing_sketch() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let mut doc = Document::default();
        doc.load_sketch(vec![
            Curve::Line { a: [0.; 3], b: [7., 0., 0.] },
            Curve::Line { a: [7., 0., 0.], b: [7., 7., 0.] },
        ], None);
        let before = doc.curves().to_vec();
        let kernel = Kernel::with_engine(engine);
        let mut model = Modeling::default();
        model.profile_solid(ShapeKind::Pipe);
        let ctx = egui::Context::default();
        let frame = |model: &mut Modeling, doc: &mut Document, events: Vec<egui::Event>| {
            let mut error = None;
            let out = ctx.run(
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 700.))), events, ..Default::default() },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| { error = model.controls(ui, doc, &kernel); });
                }
            );
            (out, error)
        };
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        let click = |model: &mut Modeling, doc: &mut Document, label: &str| {
            let (out, _) = frame(model, doc, vec![]);
            let pos = out.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap_or_else(|| panic!("Missing UI control: {label}"));
            let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(model, doc, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(model, doc, vec![press(false)])
        };
        let edit = |model: &mut Modeling, doc: &mut Document, label: &str, value: &str| {
            click(model, doc, label);
            frame(model, doc, vec![
                egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND },
                egui::Event::Text(value.into()),
            ]);
            // Losing numeric focus should update the preview, not apply.
            click(model, doc, "Pipe")
        };
        let (out, error) = frame(&mut model, &mut doc, vec![]);
        assert!(error.unwrap().contains("Not enough straight length"));
        assert!(doc.bodies().is_empty());
        assert!(model.preview(&doc, &kernel).is_empty());
        assert_eq!(doc.curves(), before);
        println!("{engine:?}: OD8 default R8 refuses 7mm + 7mm open sketch.");
        assert!(out.shapes.iter().any(|s| find(&s.shape, "Custom elbow radius").is_some()), "missing custom radius control");
        click(&mut model, &mut doc, "Custom elbow radius");
        let (_, error) = edit(&mut model, &mut doc, "8.00 mm", "4");
        assert!(error.unwrap().contains("larger than half the outside diameter"));
        // Enter must do nothing while the requested bend is invalid.
        frame(&mut model, &mut doc, vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        assert!(doc.bodies().is_empty());
        assert_eq!(doc.curves(), before);
        assert_eq!(doc.history_depth(), 0);
        assert!(model.preview(&doc, &kernel).is_empty());
        let (_, error) = edit(&mut model, &mut doc, "4.00 mm", "5");
        assert!(error.is_none(), "{error:?}");
        let candidate = model.shape_tool.as_ref().unwrap().candidate(&doc).unwrap().unwrap();
        let cad_model::ProfileSolid::Sweep { path, .. } = candidate.profile_solid().unwrap() else { panic!("expected round sweep"); };
        let Curve::Arc { centre, start, .. } = path[1] else { panic!("expected curved elbow"); };
        assert!((distance(centre, start) - 5.).abs() < 1e-9);
        assert_eq!(model.preview(&doc, &kernel), vec![(doc.next_body_id(), candidate.clone())]);
        let evaluated = kernel.evaluate(&candidate);
        let actual = evaluated.as_ref().as_ref().unwrap();
        assert!(actual.facts.valid && actual.facts.solids == 1 && actual.mesh.manifold);
        let length = 4. + 5. * std::f64::consts::FRAC_PI_2;
        let expected = 7. * std::f64::consts::PI * length;
        assert!((actual.facts.volume - expected).abs() < 0.02, "{engine:?}: {}", actual.facts.volume);
        assert!(doc.bodies().is_empty());
        assert_eq!(doc.curves(), before);
        click(&mut model, &mut doc, "Apply");
        assert_eq!(doc.bodies(), &[candidate]);
        assert_eq!(doc.history_depth(), 1);
        assert_eq!(doc.curves(), before);
        assert!(doc.undo());
        assert!(doc.bodies().is_empty());
        assert_eq!(doc.curves(), before);
    }
}

#[test]
fn direct_pipe_two_picked_points_create_separate_hollow_solid_with_one_undo() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let mut doc = Document::from_bodies(vec![
            Body::new([0.; 3], [10.; 3]).unwrap(),
            Body::new([30., 0., 5.], [10.; 3]).unwrap(),
            Body::new([60., 0., 0.], [10.; 3]).unwrap(),
            Body::new([90., 0., 15.], [10.; 3]).unwrap(),
        ]);
        let ids: Vec<_> = doc.ids().collect();
        let locked_layer = doc.add_layer("Locked endpoints");
        doc.layer_mut(locked_layer).unwrap().locked = true;
        let mut info = doc.body_info(ids[2]);
        info.layer = locked_layer;
        doc.set_body_info(ids[2], info);
        let mut info = doc.body_info(ids[3]);
        info.visible = false;
        doc.set_body_info(ids[3], info);
        let locked_sketch = doc.load_sketch(vec![Curve::Line { a: [110., 0., 15.], b: [120., 0., 15.] }], None);
        let mut info = doc.sketch_info(locked_sketch);
        info.layer = locked_layer;
        doc.set_sketch_info(locked_sketch, info);
        let original_bodies = doc.bodies().to_vec();
        let original_curves = doc.curves().to_vec();
        let original_history = doc.history_depth();
        let kernel = Kernel::with_engine(engine);
        let camera = Camera { yaw: 0., pitch: std::f32::consts::FRAC_PI_2, focus: Some(([65., 5., 0.], 80.)), ..Camera::default() };
        let view = View::new(doc.bodies(), &camera, 1.25);
        let mut display = project_bodies(doc.ids().zip(doc.bodies()).filter(|(id, _)| doc.is_body_shown(*id)), &kernel, view, None);
        display.locked = doc.ids().filter(|id| doc.is_body_locked(*id)).collect();
        let mut model = Modeling::default();
        model.profile_solid(ShapeKind::Pipe);
        let ctx = egui::Context::default();
        let frame = |model: &mut Modeling, doc: &mut Document, events: Vec<egui::Event>| {
            let mut error = None;
            let out = ctx.run(
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 700.))), events, ..Default::default() },
                |ctx| { egui::CentralPanel::default().show(ctx, |ui| { error = model.controls(ui, doc, &kernel); }); },
            );
            (out, error)
        };
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        let click = |model: &mut Modeling, doc: &mut Document, label: &str| {
            let (out, _) = frame(model, doc, vec![]);
            let pos = out.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap_or_else(|| panic!("Missing UI control: {label}"));
            let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(model, doc, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(model, doc, vec![press(false)])
        };
        let pick = |model: &mut Modeling, doc: &mut Document, at| {
            let pos = cursor(view, at);
            model.hover(pos, view, &display, doc, &kernel, [1000., 800.], 9.);
            model.press(pos, view, &display, doc, &kernel);
        };
        let (out, _) = frame(&mut model, &mut doc, vec![]);
        assert!(out.shapes.iter().any(|s| find(&s.shape, "Direct straight pipe (two points)").is_some()), "Pipe still requires an existing sketch");
        click(&mut model, &mut doc, "Direct straight pipe (two points)");
        // A locked visible body or sketch can't supply a point; no
        // substitution of the ground behind either one.
        for p in [[65., 5., 10.], [115., 0., 15.]] {
            pick(&mut model, &mut doc, p);
            assert!(model.error.is_some(), "{engine:?}: accepted locked point {p:?}");
            assert!(model.shape_tool.as_ref().unwrap().candidate(&doc).is_none());
        }
        // A hidden body supplies no snap target; blank ground remains an
        // explicit available plane at Z=0, not the hidden face's Z=25.
        let pos = cursor(view, [95., 5., 25.]);
        model.hover(pos, view, &display, &doc, &kernel, [1000., 800.], 9.);
        assert_eq!(model.measure_hover.unwrap().0[2], 0.);
        pick(&mut model, &mut doc, [5., 5., 10.]);
        assert!(model.shape_tool.as_ref().unwrap().candidate(&doc).is_none());
        pick(&mut model, &mut doc, [5., 5., 10.]);
        assert!(model.error.is_some());
        assert!(model.shape_tool.as_ref().unwrap().candidate(&doc).is_none());
        // Enter after one valid point must not create any geometry.
        frame(&mut model, &mut doc, vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        assert_eq!(doc.bodies(), original_bodies);
        pick(&mut model, &mut doc, [35., 5., 15.]);
        let candidate = model.shape_tool.as_ref().unwrap().candidate(&doc).unwrap().unwrap();
        let cad_model::ProfileSolid::Sweep { path, .. } = candidate.profile_solid().unwrap() else { panic!("expected round sweep"); };
        assert_eq!(path, &[Curve::Line { a: [5., 5., 10.], b: [35., 5., 15.] }]);
        let evaluated = kernel.evaluate(&candidate);
        let actual = evaluated.as_ref().as_ref().unwrap();
        assert!(actual.facts.valid && actual.facts.solids == 1 && actual.mesh.manifold);
        assert!((actual.facts.volume - (925_f64).sqrt() * 7. * std::f64::consts::PI).abs() < 1e-5, "{engine:?}: {}", actual.facts.volume);
        let preview = model.preview(&doc, &kernel);
        assert_eq!(preview.last().unwrap().1, candidate);
        assert_eq!(doc.bodies(), original_bodies);
        assert_eq!(doc.curves(), original_curves);
        assert_eq!(doc.history_depth(), original_history);
        click(&mut model, &mut doc, "Apply");
        assert_eq!(doc.bodies().last().unwrap(), &candidate);
        assert_eq!(&doc.bodies()[..original_bodies.len()], original_bodies.as_slice());
        assert_eq!(doc.history_depth(), original_history + 1);
        assert_eq!(doc.curves(), original_curves);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(reopened.bodies(), doc.bodies());
        assert_eq!(reopened.curves(), doc.curves());
        assert!(doc.undo());
        assert_eq!(doc.bodies(), original_bodies);
        assert_eq!(doc.curves(), original_curves);
        // Direct mode can be cancelled with a complete route without edits.
        model.profile_solid(ShapeKind::Pipe);
        click(&mut model, &mut doc, "Direct straight pipe (two points)");
        pick(&mut model, &mut doc, [5., 5., 10.]);
        pick(&mut model, &mut doc, [35., 5., 15.]);
        assert!(model.shape_tool.as_ref().unwrap().candidate(&doc).unwrap().is_ok());
        click(&mut model, &mut doc, "Clear pipe points");
        assert!(model.shape_tool.as_ref().unwrap().candidate(&doc).is_none());
        // Actual blank ground picks do not need a sketch or inferred height.
        pick(&mut model, &mut doc, [20., 20., 0.]);
        pick(&mut model, &mut doc, [40., 20., 0.]);
        let ground = model.shape_tool.as_ref().unwrap().candidate(&doc).unwrap().unwrap();
        let cad_model::ProfileSolid::Sweep { path, .. } = ground.profile_solid().unwrap() else { panic!("expected straight sweep"); };
        let Curve::Line { a, b } = path[0] else { panic!("expected line"); };
        assert_eq!((a[2], b[2]), (0., 0.));
        assert!(distance(a, [20., 20., 0.]) < 1e-4 && distance(b, [40., 20., 0.]) < 1e-4, "{a:?} {b:?}");
        pick(&mut model, &mut doc, [50., 20., 0.]);
        assert!(model.error.is_some(), "complete route must not silently restart");
        assert_eq!(model.shape_tool.as_ref().unwrap().candidate(&doc).unwrap().unwrap(), ground);
        click(&mut model, &mut doc, "Cancel   Esc");
        assert!(model.shape_tool.is_none());
        assert_eq!(doc.bodies(), original_bodies);
        assert_eq!(doc.curves(), original_curves);

        // A visible imported mesh has no evaluated flat-face plane or snap
        // targets. Do not create an invented ground point behind its face.
        let stock = Document::from_bodies(vec![Body::new([0.; 3], [10.; 3]).unwrap()]);
        let (bytes, _) = cad_io::prepare_stl(&stock, &kernel).unwrap();
        let imported = Document::from_bodies(vec![Body::imported_mesh(cad_io::read_stl(&bytes).unwrap()).unwrap()]);
        let mesh_view = View::new(imported.bodies(), &camera, 1.25);
        let mesh_display = project_bodies(imported.ids().zip(imported.bodies()), &kernel, mesh_view, None);
        let pos = cursor(mesh_view, [5., 5., 10.]);
        assert!(camera::frontmost_face(&mesh_display, pos).is_some());
        assert!(pipe_point(pos, mesh_view, &mesh_display, &imported, &kernel, [1000., 800.], 9.).is_none());
    }
}

#[test]
fn direct_pipe_does_not_pick_visual_only_assembly_pose_as_model_point() {
    let kernel = Kernel::default();
    let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [10.; 3]).unwrap()]);
    let camera = Camera { yaw: 0., pitch: std::f32::consts::FRAC_PI_2, focus: Some(([15., 5., 0.], 40.)), ..Camera::default() };
    let view = View::new(doc.bodies(), &camera, 1.25);
    let posed = view.posed(glam::DMat3::IDENTITY, glam::DVec3::new(20., 0., 0.));
    let display = project_bodies(doc.ids().zip(doc.bodies()), &kernel, posed, None);
    let posed_cursor = cursor(posed, [5., 5., 10.]);
    assert!(camera::frontmost_face(&display, posed_cursor).is_some());
    let picked = pipe_point(posed_cursor, view, &display, &doc, &kernel, [1000., 800.], 9.);
    println!("Visual assembly face moved +20mm; actual direct pipe resolver returned {picked:?}");
    assert!(picked.is_none(), "a display-only pose is not a CAD location");
    let mut model = Modeling::default();
    model.profile_solid(ShapeKind::Pipe);
    let ctx = egui::Context::default();
    let frame = |model: &mut Modeling, doc: &mut Document, events: Vec<egui::Event>| {
        ctx.run(
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 700.))), events, ..Default::default() },
            |ctx| { egui::CentralPanel::default().show(ctx, |ui| { model.controls(ui, doc, &kernel); }); },
        )
    };
    fn find(shape: &egui::Shape) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.job.text == "Direct straight pipe (two points)" => Some(t.pos + t.galley.size() / 2.),
            egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
            _ => None,
        }
    }
    let out = frame(&mut model, &mut doc, vec![]);
    let pos = out.shapes.iter().find_map(|s| find(&s.shape)).unwrap();
    let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
    frame(&mut model, &mut doc, vec![egui::Event::PointerMoved(pos), press(true)]);
    frame(&mut model, &mut doc, vec![press(false)]);
    model.hover(posed_cursor, view, &display, &doc, &kernel, [1000., 800.], 9.);
    model.press(posed_cursor, view, &display, &mut doc, &kernel);
    assert!(model.error.as_ref().unwrap().contains("normal model view"));
    assert!(model.shape_tool.as_ref().unwrap().candidate(&doc).is_none());
    assert!(model.measure_hover.is_none());

    // An identity pose represents the same actual model, so it doesn't
    // disable picking. Returning to ordinary view resumes actual picks.
    let identity = view.posed(glam::DMat3::IDENTITY, glam::DVec3::ZERO);
    let identity_display = project_bodies(doc.ids().zip(doc.bodies()), &kernel, identity, None);
    let start = cursor(view, [5., 5., 10.]);
    assert_eq!(pipe_point(start, view, &identity_display, &doc, &kernel, [1000., 800.], 9.).unwrap().0, [5., 5., 10.]);
    let normal_display = project_bodies(doc.ids().zip(doc.bodies()), &kernel, view, None);
    assert_eq!(measure_point(start, view, &normal_display, &doc, &kernel, [1000., 800.], 9.).unwrap().0, [5., 5., 10.]);
    model.hover(start, view, &normal_display, &doc, &kernel, [1000., 800.], 9.);
    model.press(start, view, &normal_display, &mut doc, &kernel);
    assert!(model.error.is_none());
    let end = cursor(view, [25., 5., 0.]);
    model.hover(end, view, &normal_display, &doc, &kernel, [1000., 800.], 9.);
    model.press(end, view, &normal_display, &mut doc, &kernel);
    let candidate = model.shape_tool.as_ref().unwrap().checked_candidate(&doc, &kernel).unwrap().unwrap();
    let cad_model::ProfileSolid::Sweep { path, .. } = candidate.profile_solid().unwrap() else { panic!("expected straight pipe"); };
    let Curve::Line { a, b } = path[0] else { panic!("expected line"); };
    assert_eq!(a, [5., 5., 10.]);
    assert!(distance(b, [25., 5., 0.]) < 1e-4);
    assert_eq!(doc.bodies().len(), 1);
    assert_eq!(doc.history_depth(), 0);
}

#[test]
fn split_with_alignment_pin_creates_two_blind_sockets_and_one_separate_undoable_pin() {
    let original = Body::new([0.; 3], [40., 30., 20.]).unwrap().drawn();
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        for axis in [0, 2] {
            let kernel = Kernel::with_engine(engine);
            let mut doc = Document::from_bodies(vec![original.clone()]);
            let id = doc.id_at(0).unwrap();
            let mut info = doc.body_info(id);
            info.name = "Housing".into();
            doc.set_body_info(id, info.clone());
            let mut model = Modeling::default();
            model.split_axis = axis;
            model.split_tool(&doc, Some(id), &kernel);
            model.split_pin.enabled = true;
            model.split_pin.clearance = if axis == 0 { -0.1 } else { 0.2 };
            let radius = (model.split_pin.diameter + model.split_pin.clearance) / 2.;
            let depth = model.split_pin.length / 2. + model.split_pin.extra_depth;
            let removed = std::f64::consts::PI * radius.powi(2) * depth;
            let preview = model.preview(&doc, &kernel);
            assert_eq!(preview.len(), 3, "{engine:?} axis {axis}");
            assert_eq!(doc.bodies(), &[original.clone()]);
            assert_eq!(doc.history_depth(), 0);
            model.commit(&mut doc, &kernel);
            assert!(model.error.is_none(), "{engine:?} axis {axis}: {:?}", model.error);
            assert_eq!(doc.history_depth(), 1);
            assert_eq!(doc.bodies().len(), 3);
            assert_eq!(doc.body_info(id), info);
            let ids: Vec<_> = doc.ids().collect();
            assert!(doc.body_info(ids[1]).name.contains("other half"));
            assert!(doc.body_info(ids[2]).name.contains("alignment pin"));
            assert!(doc.bodies()[2].bounds().0[0] > original.bounds().1[0]);
            for (k, body) in doc.bodies().iter().enumerate() {
                let evaluated = kernel.evaluate(body);
                let solid = evaluated.as_ref().as_ref().unwrap();
                assert!(solid.mesh.manifold && solid.facts.valid && solid.facts.solids == 1);
                let expected = if k == 2 { 40. * std::f64::consts::PI } else { 12000. - removed };
                assert!((solid.facts.volume - expected).abs() < 1e-5, "{engine:?} axis {axis} piece {k}: {}", solid.facts.volume);
                let diameter = if k == 2 { 4. } else { 2. * radius };
                let mesh = cad_plop::Plop::mesh(&kernel, body).unwrap();
                assert!(mesh.faces.iter().any(|s| matches!(s, cad_model::Surface::Cylinder { radius } if (2. * radius - diameter).abs() < 1e-7)));
            }
            let file = cad_io::write_3mf(&doc, &kernel).unwrap();
            assert_eq!(file.objects, 3);
            let bytes = String::from_utf8_lossy(&file.bytes);
            assert!(bytes.contains("alignment pin"));
            let after = doc.bodies().to_vec();
            assert!(doc.undo());
            assert_eq!(doc.bodies(), &[original.clone()]);
            assert_eq!(doc.body_info(id), info);
            assert!(doc.redo());
            assert_eq!(doc.bodies(), after.as_slice());
            assert!(doc.body_info(ids[2]).name.contains("alignment pin"));
        }
    }
}

#[test]
fn split_pin_top_wall_gridhaus_uses_checked_seam_surfaces() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let original = crate::gridhaus::template().bodies()[0].clone();
        let actual = kernel.evaluate(&original);
        let actual = actual.as_ref().as_ref().unwrap();
        assert!(actual.facts.valid && actual.mesh.checked_print_triangles().is_some());
        let mut doc = Document::from_bodies(vec![original.clone()]);
        let id = doc.id_at(0).unwrap();
        let mut model = Modeling::default(); model.split_axis=0;
        model.split_tool(&doc,Some(id),&kernel);
        model.split_at=60.; model.split_pin.enabled=true;
        model.split_pin.diameter=3.; model.split_pin.clearance=0.2;
        model.split_pin.centre=[60.,100.,77.];
        let (_,pieces)=model.split_pieces(&doc,&kernel).unwrap();
        let plan=pieces.unwrap();
        for (i, body) in [&plan.low,&plan.high,plan.pin.as_ref().unwrap()].iter().enumerate() {
            let shape=kernel.evaluate(body);
            let shape=shape.as_ref().as_ref().unwrap_or_else(|e| panic!("{engine:?} piece {i}: {e}"));
            eprintln!("{engine:?} piece {i}: raw manifold={}, checked={}, bounds={:?}..{:?}", shape.mesh.manifold, shape.mesh.checked_print_triangles().is_some(), shape.facts.lower,shape.facts.upper);
            assert!(shape.facts.valid && shape.mesh.checked_print_triangles().is_some());
            let piece=Document::from_bodies(vec![(*body).clone()]);
            assert!(cad_io::prepare_stl(&piece,&kernel).is_ok());
            assert!(cad_io::write_3mf(&piece,&kernel).is_ok());
        }
        plan.validate(&kernel).unwrap_or_else(|e| panic!("{engine:?}: {e}"));
        let preview=model.preview(&doc,&kernel); assert_eq!(preview.len(),3);
        assert_eq!(doc.bodies(), &[original.clone()]);
        let history=doc.history_depth(); model.commit(&mut doc,&kernel);
        assert!(model.error.is_none(), "{engine:?} {:?}",model.error);
        assert_eq!(doc.history_depth(),history+1); assert_eq!(doc.bodies().len(),3);
        let removed=std::f64::consts::PI*1.6f64.powi(2)*5.25*2.;
        let total: f64=doc.bodies()[..2].iter().map(|b|kernel.evaluate(b).as_ref().as_ref().unwrap().facts.volume).sum();
        assert!((total-(actual.facts.volume-removed)).abs()<1e-5);
        assert_eq!(cad_io::write_3mf(&doc,&kernel).unwrap().objects,3);
        let after=doc.bodies().to_vec(); assert!(doc.undo()); assert_eq!(doc.bodies(), &[original]); assert!(doc.redo()); assert_eq!(doc.bodies(),after.as_slice());
    }
}

#[test]
fn split_uses_evaluated_bounds_and_conserves_extended_solid() {
    let points = [[40., 0., 0.], [40., 30., 0.], [40., 30., 20.], [40., 0., 20.]];
    let normal = [1., 0., 0.];
    let original = Body::new([0.; 3], [40., 30., 20.]).unwrap().drawn()
        .with_feature(Feature::Extrude {
            profile: Profile {
                normal,
                curves: (0..4).map(|i| Curve::Line { a: points[i], b: points[(i + 1) % 4] }).collect(),
            },
            distance: 100.,
        }).unwrap();
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let evaluated = kernel.evaluate(&original);
        let source = &evaluated.as_ref().as_ref().unwrap().facts;
        assert!((source.upper[0] - 140.).abs() < 1e-6);
        assert!((source.volume - 84000.).abs() < 1e-5);
        assert!(original.bounds().1[0] < 140.);
        for (axis, pinned) in [(0, false), (2, false), (2, true)] {
            let mut doc = Document::from_bodies(vec![original.clone()]);
            let mut model = Modeling::default();
            model.split_axis = axis;
            model.split_tool(&doc, doc.id_at(0), &kernel);
            assert!((model.split_at - if axis == 0 { 70. } else { 10. }).abs() < 1e-6);
            assert!((model.split_pin.centre[0] - 70.).abs() < 1e-6);
            let ring = model.split_plane_ring(&doc, &kernel).unwrap();
            assert!(ring.iter().all(|p| (p[axis] - model.split_at).abs() < 1e-6));
            for coordinate in 0..3 {
                if coordinate != axis {
                    let low = ring.iter().map(|p| p[coordinate]).fold(f64::INFINITY, f64::min);
                    let high = ring.iter().map(|p| p[coordinate]).fold(f64::NEG_INFINITY, f64::max);
                    assert!((low - (source.lower[coordinate] - 4.)).abs() < 1e-6);
                    assert!((high - (source.upper[coordinate] + 4.)).abs() < 1e-6);
                }
            }
            assert_eq!(ring[0], ring[4]);
            // The overlay uses the cached source, not a second solid evaluation.
            assert!(std::rc::Rc::ptr_eq(&evaluated, &kernel.evaluate(&original)));
            model.split_pin.enabled = pinned;
            let preview = model.preview(&doc, &kernel);
            assert_eq!(preview.len(), if pinned { 3 } else { 2 });
            assert_eq!(doc.bodies(), &[original.clone()]);
            // Exercise the actual keyboard Apply path on ordinary and pinned splits.
            let ctx = egui::Context::default();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))),
                events: vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    model.controls(ui, &mut doc, &kernel);
                });
            });
            assert!(model.error.is_none(), "{engine:?} axis {axis} pinned {pinned}: {:?}", model.error);
            assert_eq!(doc.history_depth(), 1);
            assert_eq!(doc.bodies().len(), if pinned { 3 } else { 2 });
            let volumes: Vec<_> = doc.bodies().iter().map(|body| {
                let evaluated = kernel.evaluate(body);
                let facts = &evaluated.as_ref().as_ref().unwrap().facts;
                assert!(facts.valid);
                facts.volume
            }).collect();
            let socket_volume = std::f64::consts::PI * 2.1_f64.powi(2) * 5.25;
            let removed = if pinned { 2. * socket_volume } else { 0. };
            assert!((volumes[0] + volumes[1] + removed - 84000.).abs() < 1e-5);
            if pinned {
                let pin = kernel.evaluate(&doc.bodies()[2]);
                assert!(pin.as_ref().as_ref().unwrap().facts.lower[0] > 140.);
            }
            assert!(doc.undo());
            assert_eq!(doc.bodies(), &[original.clone()]);
        }
    }
}

#[test]
fn split_pin_rejects_through_breakout_edge_breakout_hollows_and_stl_without_editing() {
    let kernel = Kernel::default();
    let solid = Body::new([0.; 3], [40., 30., 20.]).unwrap().drawn();
    let hollow = solid.with_feature(Feature::Hole {
        centre: [20., 15., 20.], direction: [0., 0., -1.], diameter: 2.,
    }).unwrap();
    let thin = Body::new([0.; 3], [40., 30., 10.5]).unwrap().drawn();
    for (i, original) in [thin, solid.clone(), hollow, solid.clone()].into_iter().enumerate() {
        let mut doc = Document::from_bodies(vec![original.clone()]);
        let mut model = Modeling::default();
        model.split_tool(&doc, doc.id_at(0), &kernel);
        model.split_pin.enabled = true;
        if i == 0 { model.split_at = 5.25; } // actual socket depth exactly meets both outer faces.
        if i == 1 { model.split_pin.centre[0] = 2.1; } // actual socket is tangent to outside.
        if i == 3 { model.split_pin.clearance = f64::NAN; }
        model.commit(&mut doc, &kernel);
        let error = model.error.as_deref().unwrap_or("");
        if i < 3 {
            assert!(error.contains("Not enough material"), "case {i}: {error}");
        } else {
            assert!(error.contains("finite positive"), "case {i}: {error}");
        }
        assert_eq!(doc.bodies(), &[original]);
        assert_eq!(doc.history_depth(), 0);
    }
    let mut raw = Vec::new();
    cad_io::write_stl(&Document::from_bodies(vec![solid]), &cad_model::BoxKernel, &mut raw).unwrap();
    let imported = Body::imported_mesh(cad_io::read_stl(&raw).unwrap()).unwrap();
    let mut doc = Document::from_bodies(vec![imported.clone()]);
    let mut model = Modeling::default();
    model.split_tool(&doc, doc.id_at(0), &kernel);
    model.split_pin.enabled = true;
    model.commit(&mut doc, &kernel);
    assert!(model.error.as_deref().unwrap().contains("Imported STL"));
    assert_eq!(doc.history_depth(), 0);
    assert_eq!(doc.bodies(), &[imported]);
}

#[test]
fn regular_split_remains_two_parts_without_a_pin_by_default() {
    let kernel = Kernel::default();
    let original = Body::new([0.; 3], [20., 12., 10.]).unwrap().drawn();
    let mut doc = Document::from_bodies(vec![original.clone()]);
    let mut model = Modeling::default();
    model.split_pin.enabled = true;
    model.split_tool(&doc, doc.id_at(0), &kernel);
    assert!(!model.split_pin.enabled, "a new split starts without a pin");
    model.commit(&mut doc, &kernel);
    assert!(model.error.is_none(), "{:?}", model.error);
    assert_eq!(doc.bodies().len(), 2);
    assert_eq!(doc.history_depth(), 1);
    assert!(doc.undo());
    assert_eq!(doc.bodies(), &[original]);
}

#[test]
fn draw_pull_drag_and_reopen() {
    let mut doc = Document::default();
    let kernel = crate::test_engine::kernel();
    let mut model = Modeling::default();
    let camera = Camera::default();
    let view = View::new(doc.bodies(), &camera, 1.5);
    let blank = Projection::default();
    model.rectangle();
    for p in [[0., 0., 0.], [20., 10., 0.]] {
        let hit = cursor(view, p);
        model.motion(hit, view);
        model.press(hit, view, &blank, &mut doc, &kernel);
    }
    assert!(doc.bodies().is_empty());
    let end = cursor(view, [20., 10., 8.]);
    model.motion(end, view);
    assert_eq!(model.readout(&doc).as_deref(), Some("Height 8 mm"));
    assert!(doc.bodies().is_empty());
    model.press(end, view, &blank, &mut doc, &kernel);
    let id = doc.id_at(0).unwrap();
    let check = |doc: &Document, h: f64| {
        let body = &doc.bodies()[doc.index_of(id).unwrap()];
        assert_eq!(body.extrusion(), Some(([0.; 3], h)));
        let exact = kernel.evaluate(body);
        let solid = exact.as_ref().as_ref().unwrap();
        assert!(solid.mesh.manifold && solid.facts.valid);
        assert_eq!((solid.facts.solids, solid.facts.planar_faces), (1, 6));
        assert!((solid.facts.volume - h * 200.).abs() < 1e-6);
        println!("height {h} mm, OCCT volume {:.12} mm³", solid.facts.volume);
    };
    check(&doc, 8.);
    let view = View::new(doc.bodies(), &camera, 1.5);
    let displayed = project_bodies(doc.ids().zip(doc.bodies()), &kernel, view, None);
    model.pull();
    model.press(
        cursor(view, [10., 5., 8.]),
        view,
        &displayed,
        &mut doc,
        &kernel,
    );
    assert!(model.dragging());
    model.motion(cursor(view, [10., 5., 12.]), view);
    assert_eq!(
        model.readout(&doc).as_deref(),
        Some("+Z 4 mm → Height 12 mm")
    );
    check(&doc, 8.);
    model.commit(&mut doc, &kernel);
    check(&doc, 12.);
    assert!(doc.undo());
    check(&doc, 8.);
    assert!(doc.undo());
    assert!(doc.bodies().is_empty());
    assert!(doc.redo() && doc.redo());
    check(&doc, 12.);
    let mut bytes = Vec::new();
    cad_io::encode(&doc, &mut bytes).unwrap();
    let decoded = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(decoded.bodies(), doc.bodies());
    assert_eq!(kernel.booleans(), 0);
}

#[test]
fn cancel_incomplete_profile_and_extrude_downwards() {
    let mut doc = Document::default();
    let view = View::new(&[], &Camera::default(), 1.);
    let kernel = crate::test_engine::kernel();
    let blank = Projection::default();
    let mut model = Modeling::default();
    model.rectangle();
    model.press(cursor(view, [3., 2., 0.]), view, &blank, &mut doc, &kernel);
    model.commit(&mut doc, &kernel);
    model.press(cursor(view, [3., 9., 0.]), view, &blank, &mut doc, &kernel);
    assert!(model.error.is_some());
    model.cancel();
    assert!(!doc.undo());
    for cancel in [true, false] {
        model.rectangle();
        for p in [[23., 12., 0.], [3., 2., 0.]] {
            model.press(cursor(view, p), view, &blank, &mut doc, &kernel);
        }
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_some());
        assert!(doc.bodies().is_empty());
        model.motion(cursor(view, [3., 2., -8.]), view);
        if cancel {
            model.cancel();
            assert!(!doc.undo());
        } else {
            model.commit(&mut doc, &kernel);
        }
    }
    let body = &doc.bodies()[0];
    assert_eq!(body.origin(), [3., 2., -8.]);
    assert_eq!(body.extrusion(), Some(([3., 2., 0.], -8.)));
    let exact = kernel.evaluate(body);
    assert!((exact.as_ref().as_ref().unwrap().facts.volume - 1600.).abs() < 1e-6);
    let mut bytes = Vec::new();
    cad_io::encode(&doc, &mut bytes).unwrap();
    assert_eq!(
        cad_io::decode(std::str::from_utf8(&bytes).unwrap())
            .unwrap()
            .bodies(),
        doc.bodies()
    );
}

const PI: f64 = std::f64::consts::PI;

#[test]
fn drip_lip_profile_has_requested_bounds_and_volume() {
    let body = crate::shape_tools::drip_lip([12., 20., 30.], 40., 8., 5., 1.).unwrap();
    assert_eq!(body.origin(), [12., 20., 25.]);
    assert_eq!(body.size(), [8., 40., 5.]);
    let facts = crate::test_engine::kernel().evaluate(&body);
    let solid = facts.as_ref().as_ref().unwrap();
    assert!((solid.facts.volume - 40. * (8. + 5. - 1.)).abs() < 1e-6);
}

#[test]
fn drip_lip_rejects_nonfinite_nonpositive_and_too_thick_profiles() {
    for values in [
        (0., 8., 5., 1.),
        (40., 0., 5., 1.),
        (40., 8., 0., 1.),
        (40., 8., 5., 0.),
        (40., 1., 5., 1.),
        (40., 8., 1., 1.),
        (f64::NAN, 8., 5., 1.),
        (40., f64::INFINITY, 5., 1.),
    ] {
        assert!(
            crate::shape_tools::drip_lip([0.; 3], values.0, values.1, values.2, values.3).is_err(),
            "{values:?}"
        );
    }
    assert!(crate::shape_tools::drip_lip([f64::NAN, 0., 0.], 40., 8., 5., 1.).is_err());
}

fn volume(doc: &Document, kernel: &crate::test_engine::TestKernel) -> f64 {
    let evaluated = kernel.evaluate(&doc.bodies()[0]);
    let solid = evaluated.as_ref().as_ref().unwrap();
    assert!(solid.facts.valid && solid.facts.solids == 1 && solid.mesh.manifold);
    solid.facts.volume
}

fn display(doc: &Document, kernel: &crate::test_engine::TestKernel, view: View) -> Projection {
    project_bodies(doc.ids().zip(doc.bodies()), kernel, view, None)
}

/// Draw 20 x 10 mm on XY and extrude 8 mm through the normal tool path.
fn extruded_block(kernel: &crate::test_engine::TestKernel) -> Document {
    let mut doc = Document::default();
    let mut model = Modeling::default();
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let blank = Projection::default();
    model.rectangle();
    for p in [[0., 0., 0.], [20., 10., 0.], [20., 10., 8.]] {
        let at = cursor(view, p);
        model.motion(at, view);
        model.press(at, view, &blank, &mut doc, kernel);
    }
    doc
}

const VIEWPORT: [f32; 2] = [1500., 1000.];

/// The acceptance part: block, top hole, rounded vertical edge, history, reopen, STL.
#[test]
fn mounting_block_hole_fillet_history_and_stl() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let block = 1600.;
    let drilled = 1600. - 32. * PI;
    let rounded = drilled - 8. * (1. - PI / 4.);
    let measure = |doc: &Document, want: f64, label: &str| {
        let got = volume(doc, &kernel);
        println!(
            "{label}: kernel volume {got:.12} mm³, error {:+e}",
            got - want
        );
        assert!((got - want).abs() <= 1e-6, "{label}: {got} vs {want}");
    };
    measure(&doc, block, "extruded");

    // Hole: click the top face near its middle; the centre snaps to X 10, Y 5.
    let camera = Camera::default();
    let view = View::new(doc.bodies(), &camera, 1.5);
    let shown = display(&doc, &kernel, view);
    let mut model = Modeling::default();
    model.hole();
    model.press(
        cursor(view, [10.2, 4.9, 8.]),
        view,
        &shown,
        &mut doc,
        &kernel,
    );
    let Tool::Hole(place) = model.tool else {
        panic!("no hole placement: {:?}", model.error)
    };
    assert_eq!((place.axes, place.uv), ([0, 1], [10., 5.]));
    assert_eq!(place.plane.normal, [0., 0., 1.]);
    assert_eq!(place.centre(), [10., 5., 8.]);
    assert_eq!(model.readout(&doc).as_deref(), Some("X 10, Y 5 mm · Ø4 · R2 mm"));
    assert_eq!(model.diameter, 4.);
    // The preview evaluates the cut without adding history.
    let preview = model.preview(&doc, &kernel);
    let shown_volume = kernel
        .evaluate(&preview[0].1)
        .as_ref()
        .as_ref()
        .unwrap()
        .facts
        .volume;
    assert!((shown_volume - drilled).abs() <= 1e-6);
    assert_eq!(doc.history_depth(), 1);
    model.commit(&mut doc, &kernel);
    assert!(model.error.is_none(), "{:?}", model.error);
    assert_eq!(doc.history_depth(), 2);
    measure(&doc, drilled, "drilled");

    // Fillet: hover the vertical corner edge nearest the viewer and click it.
    let view = View::new(doc.bodies(), &camera, 1.5);
    let shown = display(&doc, &kernel, view);
    let corner = [[0., 0.], [20., 0.], [20., 10.], [0., 10.]]
        .into_iter()
        .min_by(|a, b| {
            let depth = |c: &[f64; 2]| view.project([c[0], c[1], 4.])[2];
            depth(a).total_cmp(&depth(b))
        })
        .unwrap();
    let mid = cursor(view, [corner[0], corner[1], 4.]);
    model.fillet();
    model.hover(mid, view, &shown, &doc, &kernel, VIEWPORT, 10.);
    let Tool::FilletPick { hover: Some(edge) } = model.tool else {
        panic!("no edge under the cursor")
    };
    let mut ends = [edge.start, edge.end];
    ends.sort_by(|a, b| a[2].total_cmp(&b[2]));
    assert_eq!(
        ends,
        [[corner[0], corner[1], 0.], [corner[0], corner[1], 8.]]
    );
    model.press(mid, view, &shown, &mut doc, &kernel);
    assert!(matches!(model.tool, Tool::Fillet { .. }));
    assert_eq!(model.radius, 1.);
    assert_eq!(model.readout(&doc).as_deref(), Some("R 1 mm"));
    model.commit(&mut doc, &kernel);
    assert!(model.error.is_none(), "{:?}", model.error);
    measure(&doc, rounded, "drilled and filleted");

    // Undo the fillet, undo the hole, then redo both.
    assert!(doc.undo());
    measure(&doc, drilled, "undo fillet");
    assert!(doc.undo());
    measure(&doc, block, "undo hole");
    assert!(doc.redo());
    measure(&doc, drilled, "redo hole");
    assert!(doc.redo());
    measure(&doc, rounded, "redo fillet");

    // Save and reopen.
    let mut bytes = Vec::new();
    cad_io::encode(&doc, &mut bytes).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    println!("{text}");
    assert!(text.starts_with("cadscene 5 mm\n"));
    let reopened = cad_io::decode(&text).unwrap();
    assert_eq!(reopened.bodies(), doc.bodies());
    measure(&reopened, rounded, "reopened");

    // Export STL, then re-read the file bytes and measure them.
    let mut stl = Vec::new();
    let count = cad_io::write_stl(&reopened, &kernel, &mut stl).unwrap();
    let check = cad_io::check_stl(&cad_io::read_stl(&stl).unwrap());
    println!(
        "STL {count} triangles: {check:?}, mesh error {:+.6} mm³",
        check.volume - rounded
    );
    assert_eq!(check.triangles as u32, count);
    assert!(check.closed && check.oriented);
    let bounds = [check.low, check.high].concat();
    for (got, want) in bounds.iter().zip([0., 0., 0., 20., 10., 8.]) {
        assert!(
            (f64::from(*got) - want).abs() <= 1e-6,
            "STL bounds {bounds:?}"
        );
    }
    // Chords sit inside the bore and fillet arcs, so the mesh volume is close but not exact.
    assert!((check.volume - rounded).abs() < 0.05);
    // Repeated redraws and picks reused the cached solids.
    assert_eq!((kernel.booleans(), kernel.fillets()), (1, 1));
}

#[test]
fn side_face_hole_uses_the_face_normal() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    // Look at the +X face.
    let camera = Camera {
        yaw: -std::f32::consts::FRAC_PI_2,
        pitch: 0.2,
        zoom: 1.,
        ..Camera::default()
    };
    let view = View::new(doc.bodies(), &camera, 1.5);
    let shown = display(&doc, &kernel, view);
    let mut model = Modeling::default();
    model.hole();
    model.press(
        cursor(view, [20., 5.2, 3.9]),
        view,
        &shown,
        &mut doc,
        &kernel,
    );
    let Tool::Hole(place) = model.tool else {
        panic!("no placement: {:?}", model.error)
    };
    assert_eq!(place.plane.normal, [1., 0., 0.]);
    assert_eq!((place.axes, place.uv), ([1, 2], [5., 4.]));
    model.commit(&mut doc, &kernel);
    let got = volume(&doc, &kernel);
    println!("side hole volume {got:.12}");
    assert!((got - (1600. - 80. * PI)).abs() <= 1e-6);
    assert_eq!(
        doc.bodies()[0].features(),
        &[Feature::Hole {
            centre: [20., 5., 4.],
            direction: [-1., 0., 0.],
            diameter: 4.
        }]
    );
}

#[test]
fn escape_cancels_previews_and_diagonals_are_never_edges() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let shown = display(&doc, &kernel, view);
    let mut model = Modeling::default();
    // Top-face points on both diagonals, away from every real edge.
    model.fillet();
    for p in [[5., 2.5, 8.], [15., 7.5, 8.], [5., 7.5, 8.], [10., 5., 8.]] {
        model.hover(cursor(view, p), view, &shown, &doc, &kernel, VIEWPORT, 10.);
        assert!(
            matches!(model.tool, Tool::FilletPick { hover: None }),
            "{p:?}"
        );
    }
    // The real top front edge is selectable along its length.
    model.hover(
        cursor(view, [10., 0., 8.]),
        view,
        &shown,
        &doc,
        &kernel,
        VIEWPORT,
        10.,
    );
    assert!(matches!(model.tool, Tool::FilletPick { hover: Some(_) }));
    // An impossible radius previews an error and the committed body stays usable.
    model.press(cursor(view, [10., 0., 8.]), view, &shown, &mut doc, &kernel);
    model.radius = 9.;
    let (_, candidate) = model.candidate(&doc).unwrap();
    let error = kernel
        .evaluate(&candidate.unwrap())
        .as_ref()
        .as_ref()
        .err()
        .cloned();
    println!("{error:?}");
    assert!(error.unwrap().contains("Fillet 9 mm"));
    model.commit(&mut doc, &kernel);
    assert!(model.error.as_deref().unwrap().contains("Fillet 9 mm"));
    let previewed: Vec<Body> = model
        .preview(&doc, &kernel)
        .into_iter()
        .map(|(_, b)| b)
        .collect();
    assert_eq!(previewed, doc.bodies());
    assert_eq!(doc.history_depth(), 1);
    assert!((volume(&doc, &kernel) - 1600.).abs() <= 1e-6);
    // Escape on a hole preview leaves no history either.
    model.cancel();
    model.hole();
    model.press(cursor(view, [10., 5., 8.]), view, &shown, &mut doc, &kernel);
    assert!(matches!(model.tool, Tool::Hole(_)));
    model.cancel();
    assert!(!model.active());
    assert_eq!(doc.history_depth(), 1);
    assert!(doc.bodies()[0].features().is_empty());
}

/// Press on a face point and drag the cursor to where that point should go.
fn pull_face(
    doc: &mut Document,
    kernel: &crate::test_engine::TestKernel,
    camera: &Camera,
    from: Point,
    to: Point,
) -> Modeling {
    let view = View::new(doc.bodies(), camera, 1.5);
    let shown = display(doc, kernel, view);
    let mut model = Modeling::default();
    model.pull();
    model.press(cursor(view, from), view, &shown, doc, kernel);
    assert!(model.dragging(), "{:?}", model.error);
    model.motion(cursor(view, to), view);
    model.commit(doc, kernel);
    model
}

#[test]
fn pull_side_and_bottom_faces_keep_features() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let id = doc.id_at(0).unwrap();
    let camera = Camera::default();
    // +X face out by 2 mm: width 22, origin unchanged.
    pull_face(&mut doc, &kernel, &camera, [20., 5., 4.], [22., 5., 4.]);
    assert_eq!(
        (doc.bodies()[0].origin(), doc.bodies()[0].size()),
        ([0.; 3], [22., 10., 8.])
    );
    assert!((volume(&doc, &kernel) - 1760.).abs() <= 1e-6);
    // -Y face (front) out by 3 mm: the block grows towards -Y.
    pull_face(&mut doc, &kernel, &camera, [10., 0., 4.], [10., -3., 4.]);
    assert_eq!(
        (doc.bodies()[0].origin(), doc.bodies()[0].size()),
        ([0., -3., 0.], [22., 13., 8.])
    );
    // Drill the top, then pull the bottom face down 2 mm: still a through-hole.
    let model_view = View::new(doc.bodies(), &camera, 1.5);
    let shown = display(&doc, &kernel, model_view);
    let mut model = Modeling::default();
    model.hole();
    model.press(
        cursor(model_view, [10., 4., 8.]),
        model_view,
        &shown,
        &mut doc,
        &kernel,
    );
    model.commit(&mut doc, &kernel);
    let below = Camera {
        yaw: -0.65,
        pitch: -0.52,
        zoom: 1.,
        ..Camera::default()
    };
    pull_face(&mut doc, &kernel, &below, [15., 2., 0.], [15., 2., -2.]);
    let body = &doc.bodies()[doc.index_of(id).unwrap()];
    assert_eq!(
        (body.origin(), body.size()),
        ([0., -3., -2.], [22., 13., 10.])
    );
    assert_eq!(body.features().len(), 1);
    let want = 22. * 13. * 10. - std::f64::consts::PI * 4. * 10.;
    assert!(
        (volume(&doc, &kernel) - want).abs() <= 1e-6,
        "{}",
        volume(&doc, &kernel)
    );
    // Each pull is one undo step.
    assert_eq!(doc.history_depth(), 5);
    assert!(doc.undo());
    assert_eq!(doc.bodies()[0].size(), [22., 13., 8.]);
}

#[test]
fn hole_faces_cannot_be_pulled() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let shown = display(&doc, &kernel, view);
    let mut model = Modeling::default();
    model.hole();
    model.press(cursor(view, [10., 5., 8.]), view, &shown, &mut doc, &kernel);
    model.commit(&mut doc, &kernel);
    // Look straight down the bore and press on its wall.
    let top = Camera {
        yaw: 0.,
        pitch: 1.2,
        zoom: 1.,
        ..Camera::default()
    };
    let view = View::new(doc.bodies(), &top, 1.5);
    let shown = display(&doc, &kernel, view);
    model.pull();
    model.press(
        cursor(view, [10., 6.9, 6.]),
        view,
        &shown,
        &mut doc,
        &kernel,
    );
    assert!(!model.dragging());
    assert!(
        model
            .error
            .as_deref()
            .unwrap_or("")
            .contains("Curved faces"),
        "{:?}",
        model.error
    );
    model.cancel();
    assert_eq!(doc.history_depth(), 2);
}

#[test]
fn pulled_faces_carry_the_fillet_and_hole_with_them() {
    let kernel = crate::test_engine::kernel();
    let text =
        "cadscene 5 mm\nextrude-rect 0 0 0 20 10 8\nhole 10 5 8 0 0 -1 4\nfillet 20 0 0 20 0 8 1\n";
    let mut doc = cad_io::decode(text).unwrap();
    let camera = Camera::default();
    // +X face out 4 mm: the filleted corner edge moves to X 24.
    let model = pull_face(&mut doc, &kernel, &camera, [20., 6., 3.], [24., 6., 3.]);
    assert!(model.error.is_none(), "{:?}", model.error);
    let pi = std::f64::consts::PI;
    let want = 24. * 10. * 8. - 32. * pi - 8. * (1. - pi / 4.);
    assert!((volume(&doc, &kernel) - want).abs() <= 1e-6);
    // Top face up 2 mm: the vertical fillet edge grows, the hole stays through.
    let model = pull_face(&mut doc, &kernel, &camera, [4., 5., 8.], [4., 5., 10.]);
    assert!(model.error.is_none(), "{:?}", model.error);
    assert_eq!(
        doc.bodies()[0].features(),
        &[
            Feature::Hole {
                centre: [10., 5., 10.],
                direction: [0., 0., -1.],
                diameter: 4.
            },
            Feature::Fillet {
                start: [24., 0., 0.],
                end: [24., 0., 10.],
                radius: 1.
            },
        ]
    );
    let want = 24. * 10. * 10. - 40. * pi - 10. * (1. - pi / 4.);
    assert!((volume(&doc, &kernel) - want).abs() <= 1e-6);
    assert!(doc.undo() && doc.undo());
    assert_eq!(
        doc.bodies()[0].features()[1],
        Feature::Fillet {
            start: [20., 0., 0.],
            end: [20., 0., 8.],
            radius: 1.
        }
    );
}

#[test]
fn snap_steps_shift_and_free_readout() {
    let snap = Snap {
        on: true,
        step: 0.1,
        shift: false,
    };
    assert_eq!(snap.apply(2.34567), 2.3);
    assert_eq!(Snap { step: 5., ..snap }.apply(12.6), 15.);
    let free = Snap {
        shift: true,
        ..snap
    };
    assert!(!free.active());
    assert_eq!(free.apply(2.34567), 2.34567);
    assert!(Snap {
        on: false,
        shift: true,
        ..snap
    }
    .active());

    // With snap off, a rectangle corner keeps the exact cursor position.
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::default();
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let blank = Projection::default();
    let mut model = Modeling::default();
    model.snap.on = false;
    model.rectangle();
    model.press(cursor(view, [0., 0., 0.]), view, &blank, &mut doc, &kernel);
    model.motion(cursor(view, [7.25, 3.5, 0.]), view);
    let Tool::Corner { end, .. } = model.tool else {
        panic!()
    };
    assert!(
        (end[0] - 7.25).abs() < 1e-3 && (end[1] - 3.5).abs() < 1e-3,
        "{end:?}"
    );
    assert!(model.readout(&doc).unwrap().ends_with("· free"));
    // Snap back on at 0.5 mm.
    model.snap = Snap {
        on: true,
        step: 0.5,
        shift: false,
    };
    model.motion(cursor(view, [7.3, 3.6, 0.]), view);
    let Tool::Corner { end, .. } = model.tool else {
        panic!()
    };
    assert_eq!(end, [7.5, 3.5]);
    assert_eq!(model.readout(&doc).unwrap(), "7.5 × 3.5 mm");
}

#[test]
fn hover_snaps_a_corner_and_a_hole_centre_to_geometry() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let shown = display(&doc, &kernel, view);
    let mut model = Modeling::default();
    // A rectangle started near the block's far corner starts exactly on it.
    model.rectangle();
    let near = cursor(view, [20.3, 10.2, 0.]);
    model.hover(near, view, &shown, &doc, &kernel, VIEWPORT, 12.);
    model.press(near, view, &shown, &mut doc, &kernel);
    let Tool::Corner { start, .. } = model.tool else {
        panic!("{:?}", model.error)
    };
    assert_eq!(start, [20., 10.]);
    // A hole lined up with the top edges' midpoints lands in the exact middle,
    // even with a 0.5 mm grid that would round 9.7 to 9.5.
    model.cancel();
    model.snap.step = 0.5;
    model.hole();
    let p = cursor(view, [9.7, 5.2, 8.]);
    model.hover(p, view, &shown, &doc, &kernel, VIEWPORT, 12.);
    model.press(p, view, &shown, &mut doc, &kernel);
    let Tool::Hole(place) = model.tool else {
        panic!("{:?}", model.error)
    };
    assert_eq!(place.centre(), [10., 5., 8.]);
}

/// Click world points with the current tool, hovering first like a real pointer.
fn click(model: &mut Modeling, doc: &mut Document, kernel: &crate::test_engine::TestKernel, view: View, p: Point) {
    let shown = display(doc, kernel, view);
    let at = cursor(view, p);
    model.hover(at, view, &shown, doc, kernel, VIEWPORT, 12.);
    model.press(at, view, &shown, doc, kernel);
}

#[test]
fn offset_workplanes_make_loft_sections_without_construction_bodies() {
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::default();
    let camera = Camera::default();
    let mut model = Modeling::default();
    for (name, offset, radius) in [("Base", 0., 10.), ("Cap", 12., 4.)] {
        let index = doc.add_workplane(
            cad_model::Workplane::new(name, cad_model::PlaneAxis::XY, offset).unwrap(),
        );
        doc.activate_workplane(Some(index)).unwrap();
        model.workplane_changed();
        let view =
            View::new(doc.bodies(), &camera, 1.5).including_workplane(doc.active_workplane());
        model.circle();
        click(&mut model, &mut doc, &kernel, view, [0., 0., offset]);
        click(&mut model, &mut doc, &kernel, view, [radius, 0., offset]);
        assert_eq!(
            doc.curves().last(),
            Some(&Curve::Circle {
                centre: [0., 0., offset],
                normal: [0., 0., 1.],
                radius
            })
        );
    }
    assert!(doc.bodies().is_empty());
    let mut bytes = Vec::new();
    cad_io::encode(&doc, &mut bytes).unwrap();
    let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(reopened.active_workplane().unwrap().offset(), 12.);
    let body = Body::from_profile_solid(cad_model::ProfileSolid::Loft {
        sections: closed_loops(reopened.curves()),
    })
    .unwrap();
    let evaluated = kernel.evaluate(&body);
    let solid = evaluated.as_ref().as_ref().unwrap();
    assert!((solid.facts.volume - 624. * std::f64::consts::PI).abs() < 1e-6);
    assert!(solid.mesh.manifold);
}

#[test]
fn explicit_vertical_plane_overrides_the_visible_face() {
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [20., 10., 8.]).unwrap()]);
    let index = doc.add_workplane(
        cad_model::Workplane::new("Front datum", cad_model::PlaneAxis::XZ, 3.).unwrap(),
    );
    doc.activate_workplane(Some(index)).unwrap();
    let view = View::new(doc.bodies(), &Camera::default(), 1.5)
        .including_workplane(doc.active_workplane());
    let mut model = Modeling::default();
    model.line();
    click(&mut model, &mut doc, &kernel, view, [8., 3., 4.]);
    click(&mut model, &mut doc, &kernel, view, [12., 3., 4.]);
    model.finish_line(&mut doc);
    assert_eq!(
        doc.curves(),
        &[Curve::Line {
            a: [8., 3., 4.],
            b: [12., 3., 4.]
        }]
    );
}

#[test]
fn closed_and_open_polylines_on_the_ground() {
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::default();
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let mut model = Modeling::default();
    model.line();
    for p in [
        [0., 0., 0.],
        [10., 0., 0.],
        [10., 0., 0.],
        [10., 10., 0.],
        [0., 10., 0.],
    ] {
        click(&mut model, &mut doc, &kernel, view, p);
    }
    // The repeated click added nothing.
    assert_eq!(model.sketch_points.len(), 4);
    assert!(doc.curves().is_empty());
    // Near the first point the cursor snaps onto it and closes the square.
    click(&mut model, &mut doc, &kernel, view, [0.2, 0.3, 0.]);
    assert_eq!(doc.curves().len(), 4, "{:?}", model.error);
    assert_eq!(
        doc.curves()[3],
        Curve::Line {
            a: [0., 10., 0.],
            b: [0., 0., 0.]
        }
    );
    assert_eq!(doc.history_depth(), 1);
    assert!(model.sketch_points.is_empty());
    // An open polyline finishes with Enter (finish_line).
    click(&mut model, &mut doc, &kernel, view, [20., 0., 0.]);
    click(&mut model, &mut doc, &kernel, view, [25., 3., 0.]);
    model.finish_line(&mut doc);
    assert_eq!(doc.curves().len(), 5);
    assert!(doc.undo());
    assert_eq!(doc.curves().len(), 4);
    assert!(doc.undo());
    assert!(doc.curves().is_empty());
    assert!(doc.redo() && doc.redo());
    assert_eq!(doc.curves().len(), 5);
    // Escape part-way adds nothing.
    click(&mut model, &mut doc, &kernel, view, [-5., -5., 0.]);
    click(&mut model, &mut doc, &kernel, view, [-8., -5., 0.]);
    model.cancel();
    assert_eq!((doc.curves().len(), doc.history_depth()), (5, 2));
}

#[test]
fn circle_on_a_face_and_arc_on_the_ground() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let mut model = Modeling::default();
    model.circle();
    click(&mut model, &mut doc, &kernel, view, [6., 5., 8.]);
    assert_eq!(model.sketch_plane().map(|p| p.normal), Some([0., 0., 1.]));
    assert_eq!(model.readout(&doc).as_deref(), Some("R 0 mm"));
    click(&mut model, &mut doc, &kernel, view, [6., 2., 8.]);
    assert_eq!(
        doc.curves(),
        &[Curve::Circle {
            centre: [6., 5., 8.],
            normal: [0., 0., 1.],
            radius: 3.
        }]
    );
    assert_eq!(model.status.as_deref(), Some("Added a circle"));
    // Arc on the ground, away from the block: centre, start, then an end click
    // off the circle that lands on it.
    model.arc();
    for p in [[30., 0., 0.], [35., 0., 0.], [30., 7., 0.]] {
        click(&mut model, &mut doc, &kernel, view, p);
    }
    let Curve::Arc {
        centre,
        start,
        end,
        normal,
    } = doc.curves()[1]
    else {
        panic!("{:?}", doc.curves())
    };
    assert_eq!(
        (centre, start, normal),
        ([30., 0., 0.], [35., 0., 0.], [0., 0., 1.])
    );
    assert!((end[0] - 30.).abs() < 1e-9 && (end[1] - 5.).abs() < 1e-9);
    let sweep = doc.curves()[1].sweep().unwrap();
    assert!((sweep - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
    // Saved and reopened, the sketch stays the same.
    let mut bytes = Vec::new();
    cad_io::encode(&doc, &mut bytes).unwrap();
    let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(reopened.curves(), doc.curves());
    assert_eq!(reopened.bodies(), doc.bodies());
}

#[test]
fn face_grid_stops_at_voids_and_joins_at_triangle_seams() {
    let triangles = [
        [[0., 0.], [2., 0.], [2., 2.]],
        [[0., 0.], [2., 2.], [0., 2.]],
        [[0., 6.], [2., 6.], [2., 9.]],
        [[0., 6.], [2., 9.], [0., 9.]],
    ];
    assert_eq!(face_grid_intervals(&triangles, 0, 1.), [(0., 2.), (6., 9.)]);
}

#[test]
fn place_body_uses_destination_grid_and_undoes_as_one_move() {
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::from_bodies(vec![
        Body::new([0., 0., 0.], [20., 14., 8.]).unwrap(),
        Body::new([24., 0., 0.], [4., 6., 3.]).unwrap(),
    ]);
    let ids: Vec<_> = doc.ids().collect();
    let [host, moving] = [ids[0], ids[1]];
    let mut model = Modeling::default();
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let shown = display(&doc, &kernel, view);
    let at = cursor(view, [9.35, 6.65, 8.]);
    model.place_on_face(moving);
    model.hover(at, view, &shown, &doc, &kernel, VIEWPORT, 12.);
    assert_eq!(model.face.unwrap().owner.0, host);
    assert_eq!(model.snapped.as_ref().unwrap().1.point, [9., 7., 8.]);
    assert!(!model.face_lines(&doc, &kernel, None, view).is_empty());
    assert_eq!(doc.bodies()[1].bounds().0, [24., 0., 0.]);
    let preview = model.placement_view(moving, view);
    assert_eq!(cursor(preview, [26., 3., 0.]), cursor(view, [9., 7., 8.]));
    model.snap.shift = true;
    model.hover(at, view, &shown, &doc, &kernel, VIEWPORT, 12.);
    let free = model.snapped.as_ref().unwrap().1.point;
    assert!(distance(free, [9.35, 6.65, 8.]) < 1e-5);
    model.snap.shift = false;
    model.press(at, view, &shown, &mut doc, &kernel);
    assert!(!model.active());
    assert_eq!(doc.bodies()[1].bounds(), ([7., 4., 8.], [11., 10., 11.]));
    assert_eq!(doc.bodies()[0].bounds().1, [20., 14., 8.]);
    doc.undo();
    assert_eq!(doc.bodies()[1].bounds().0, [24., 0., 0.]);
    doc.redo();
    assert_eq!(doc.bodies()[1].bounds().0, [7., 4., 8.]);
}

#[test]
fn hovered_face_shows_its_grid_markers_and_edge_extent() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let shown = display(&doc, &kernel, view);
    let mut model = Modeling::default();
    model.hole();
    let over_top = cursor(view, [6.3, 3.4, 8.]);
    model.hover(over_top, view, &shown, &doc, &kernel, VIEWPORT, 12.);
    let area = model.face.expect("top face under the cursor");
    assert_eq!(
        (area.axes, area.low, area.high),
        ([0, 1], [0., 0.], [20., 10.])
    );
    // 1 mm grid inside a 20 x 10 face: 19 + 9 lines, plus the two centre lines.
    assert_eq!(
        model.face_lines(&doc, &kernel, None, view).len(),
        19 + 9 + 2
    );
    // Markers: only points on the top face (z = 8): 4 corners, 4 midpoints,
    // the face centre.
    assert!(model.markers.iter().all(|m| m.point[2] == 8.));
    let count = |k: SnapKind| model.markers.iter().filter(|m| m.kind == k).count();
    assert_eq!(
        (
            count(SnapKind::Endpoint),
            count(SnapKind::Midpoint),
            count(SnapKind::FaceCentre)
        ),
        (4, 4, 1)
    );
    // The placed hole keeps the face extent for its edge distances.
    model.press(over_top, view, &shown, &mut doc, &kernel);
    let Tool::Hole(place) = model.tool else {
        panic!("{:?}", model.error)
    };
    assert_eq!(place.area, Some(area));
    assert_eq!(place.uv, [6., 3.]);
    // Snap and grid visibility are independent.
    model.snap.on = false;
    assert_eq!(model.face_lines(&doc, &kernel, None, view).len(), 30);
    assert_eq!(
        Modeling::default()
            .face_lines(&doc, &kernel, Some(area.owner), view)
            .len(),
        30
    );
    model.grid = false;
    assert!(model.face_lines(&doc, &kernel, None, view).is_empty());
    model.cancel();
    assert!(model.face.is_none() && model.markers.is_empty());
}

#[test]
fn extrude_a_drawn_square_into_a_new_body() {
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::default();
    let corners = [[0., 0., 0.], [20., 0., 0.], [20., 10., 0.], [0., 10., 0.]];
    doc.sketch(
        (0..4)
            .map(|i| Curve::Line {
                a: corners[i],
                b: corners[(i + 1) % 4],
            })
            .collect(),
    )
    .unwrap();
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let shown = display(&doc, &kernel, view);
    let mut model = Modeling::default();
    model.extrude_sketch();
    let inside = cursor(view, [10., 5., 0.]);
    model.hover(inside, view, &shown, &doc, &kernel, VIEWPORT, 12.);
    assert!(model.extrude_hover.is_some());
    model.press(inside, view, &shown, &mut doc, &kernel);
    assert!(
        matches!(model.tool, Tool::SketchExtrude { .. }),
        "{:?}",
        model.error
    );
    model.motion(cursor(view, [10., 5., 8.]), view);
    assert_eq!(model.readout(&doc).as_deref(), Some("8 mm · new body"));
    // The preview shows the new body before it exists.
    assert_eq!(model.preview(&doc, &kernel).len(), 1);
    assert!(doc.bodies().is_empty());
    model.commit(&mut doc, &kernel);
    assert_eq!(doc.bodies().len(), 1, "{:?}", model.error);
    assert!((volume(&doc, &kernel) - 1600.).abs() <= 1e-6);
    assert!(doc.undo());
    assert!(doc.bodies().is_empty());
}

#[test]
fn a_circle_on_the_top_face_cuts_a_pocket_or_adds_a_boss() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    doc.sketch(vec![Curve::Circle {
        centre: [10., 5., 8.],
        normal: [0., 0., 1.],
        radius: 2.,
    }])
    .unwrap();
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    for (depth, want, mode) in [
        (-3., 1600. - 12. * std::f64::consts::PI, "cut"),
        (5., 1600. + 20. * std::f64::consts::PI, "join"),
    ] {
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.extrude_sketch();
        let inside = cursor(view, [10.5, 5., 8.]);
        model.hover(inside, view, &shown, &doc, &kernel, VIEWPORT, 12.);
        model.press(inside, view, &shown, &mut doc, &kernel);
        let Some((profile, host)) = model.extrude.clone() else {
            panic!("{:?}", model.error)
        };
        assert_eq!((profile.normal, host), ([0., 0., 1.], doc.id_at(0)));
        model.motion(cursor(view, [10., 5., 8. + depth]), view);
        assert_eq!(model.readout(&doc), Some(format!("{depth} mm · {mode}")));
        model.commit(&mut doc, &kernel);
        let got = volume(&doc, &kernel);
        println!("{mode} {depth} mm: {got:.9}");
        assert!((got - want).abs() <= 1e-6, "{got} vs {want}");
        assert!(doc.undo());
    }
}

#[test]
fn hidden_and_locked_items_drop_out_of_picking_snapping_and_extrude() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    doc.sketch(vec![Curve::Circle {
        centre: [10., 5., 8.],
        normal: [0., 0., 1.],
        radius: 2.,
    }])
    .unwrap();
    let id = doc.id_at(0).unwrap();
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let top = cursor(view, [6., 3., 8.]);
    // Locked: drawn and still hiding what is behind it, but a pick returns nothing.
    let mut shown = display(&doc, &kernel, view);
    assert!(camera::pick(&shown, top).is_some());
    let parts = cad_model::PARTS_LAYER;
    doc.layer_mut(parts).unwrap().locked = true;
    shown.locked = doc.ids().filter(|&id| doc.is_body_locked(id)).collect();
    assert!(camera::pick(&shown, top).is_none());
    // Locked bodies still offer snap points; hidden ones don't.
    assert!(!snapping::targets(&doc, &kernel).is_empty());
    doc.layer_mut(parts).unwrap().locked = false;
    let mut info = doc.body_info(id);
    info.visible = false;
    doc.set_body_info(id, info);
    let targets = snapping::targets(&doc, &kernel);
    // Only the sketch circle's centre is left.
    assert_eq!(targets.len(), 1, "{targets:?}");
    // A hidden sketch can't be picked for Extrude.
    let inside = cursor(view, [10.5, 5., 8.]);
    assert!(profile_under(inside, view, &doc).is_some());
    doc.layer_mut(cad_model::SKETCH_LAYER).unwrap().visible = false;
    assert!(profile_under(inside, view, &doc).is_none());
    assert!(snapping::targets(&doc, &kernel).is_empty());
}

#[test]
fn sketch_rectangles_polygons_washers_and_patterns() {
    let up = [0., 0., 1.];
    let rect = rect_corners([0., 0., 0.], [20., 10., 0.], up).unwrap();
    assert_eq!(rect[2], [20., 10., 0.]);
    assert!(rect_corners([0.; 3], [5., 0., 0.], up).is_none());
    let hex = polygon_corners([0.; 3], [10., 0., 0.], up, 6).unwrap();
    assert_eq!(hex.len(), 6);
    assert!((hex[1][0] - 5.).abs() < 1e-9 && (hex[1][1] - 75f64.sqrt()).abs() < 1e-9);
    let side_lengths: Vec<f64> = (0..hex.len())
        .map(|i| distance(hex[i], hex[(i + 1) % hex.len()]))
        .collect();
    assert!(side_lengths
        .iter()
        .all(|length| (length - side_lengths[0]).abs() < 1e-9));
    let polygon_curves: Vec<Curve> = (0..hex.len())
        .map(|i| Curve::Line {
            a: hex[i],
            b: hex[(i + 1) % hex.len()],
        })
        .collect();
    let mut polygon_doc = Document::default();
    polygon_doc.sketch(polygon_curves).unwrap();
    let loops = closed_loops(&polygon_doc.visible_curves());
    assert_eq!(loops.len(), 1);
    assert_eq!(loops[0].outline().len(), 6);
    assert!(polygon_corners([0.; 3], [10., 0., 0.], up, 0).is_none());
    assert!(polygon_corners([0.; 3], [10., 0., 0.], up, 1).is_none());
    assert!(polygon_corners([0.; 3], [10., 0., 0.], up, 2).is_none());
    assert!(polygon_corners([0.; 3], [10., 0., 0.], up, 65).is_none());
    assert!(polygon_corners([0.; 3], [0.; 3], up, 6).is_none());

    // A square with a circle inside extrudes as a washer-like plate.
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::default();
    let square: Vec<Curve> = (0..4)
        .map(|i| Curve::Line {
            a: rect[i],
            b: rect[(i + 1) % 4],
        })
        .collect();
    doc.sketch(square).unwrap();
    doc.sketch(vec![Curve::Circle {
        centre: [10., 5., 0.],
        normal: up,
        radius: 3.,
    }])
    .unwrap();
    let loops = closed_loops(&doc.visible_curves());
    let outer = loops
        .iter()
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .unwrap();
    let mut model = Modeling {
        extrude: Some((outer.clone(), None)),
        extrude_holes: loops
            .iter()
            .filter(|l| l.area() < outer.area())
            .cloned()
            .collect(),
        tool: Tool::SketchExtrude {
            anchor: [0., 0.],
            per_mm: [0., 0.01],
            distance: 4.,
        },
        ..Modeling::default()
    };
    let plate = model.new_body(&doc, &kernel).unwrap().unwrap();
    let volume = kernel
        .evaluate(&plate)
        .as_ref()
        .as_ref()
        .unwrap()
        .facts
        .volume;
    assert!(
        (volume - (800. - std::f64::consts::PI * 36.)).abs() < 1e-6,
        "{volume}"
    );

    // A row of 3 makes 2 copies 25 mm apart, as one undo step.
    doc.add(plate);
    let id = doc.ids().next().unwrap();
    model.cancel();
    model.pattern(&doc, Some(id), &kernel);
    model.pattern.kind = PatternKind::Row;
    model.pattern.count = 3;
    model.pattern.spacing = 25.;
    model.commit(&mut doc, &kernel);
    assert_eq!(doc.bodies().len(), 3);
    assert_eq!(doc.bodies()[2].origin()[0], 50.);
    doc.undo();
    assert_eq!(doc.bodies().len(), 1);
    // A 3 × 2 grid: 5 copies, the last one across and up.
    model.pattern(&doc, Some(id), &kernel);
    model.pattern.kind = PatternKind::Grid;
    model.pattern.axis = 0;
    model.pattern.count = 3;
    model.pattern.spacing = 25.;
    model.pattern.axis2 = 1;
    model.pattern.count2 = 2;
    model.pattern.spacing2 = 15.;
    model.commit(&mut doc, &kernel);
    assert_eq!(doc.bodies().len(), 6);
    let last = doc.bodies()[5].origin();
    let first = doc.bodies()[0].origin();
    assert_eq!([last[0] - first[0], last[1] - first[1]], [50., 15.]);
    doc.undo();
    assert_eq!(doc.bodies().len(), 1);
    // Mirrored and joined across its own high X side: one body twice as long.
    model.pattern(&doc, Some(id), &kernel);
    model.pattern.kind = PatternKind::Mirror;
    model.pattern.join = true;
    model.commit(&mut doc, &kernel);
    assert_eq!(doc.bodies().len(), 1);
    let joined = kernel.evaluate(&doc.bodies()[0]);
    let v = joined.as_ref().as_ref().unwrap().facts.volume;
    assert!(
        (v - 2. * (800. - std::f64::consts::PI * 36.)).abs() < 1e-6,
        "{v}"
    );
}

#[test]
fn shift_click_adds_edges_to_one_fillet() {
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::default();
    doc.add(Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap());
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let shown = display(&doc, &kernel, view);
    let mut corners = [[0., 0.], [20., 0.], [20., 10.], [0., 10.]];
    corners.sort_by(|a, b| {
        let depth = |c: &[f64; 2]| view.project([c[0], c[1], 4.])[2];
        depth(a).total_cmp(&depth(b))
    });
    let mut model = Modeling::default();
    model.fillet();
    for (k, corner) in corners[..2].iter().enumerate() {
        let at = cursor(view, [corner[0], corner[1], 4.]);
        model.snap.shift = k > 0;
        model.hover(at, view, &shown, &doc, &kernel, VIEWPORT, 10.);
        model.press(at, view, &shown, &mut doc, &kernel);
    }
    assert_eq!(model.more_edges.len(), 1);
    assert_eq!(model.readout(&doc).as_deref(), Some("R 1 mm × 2 edges"));
    model.commit(&mut doc, &kernel);
    assert!(model.error.is_none(), "{:?}", model.error);
    assert_eq!(doc.history_depth(), 2);
    let v = kernel
        .evaluate(&doc.bodies()[0])
        .as_ref()
        .as_ref()
        .unwrap()
        .facts
        .volume;
    assert!(
        (v - (1600. - 2. * (1. - std::f64::consts::FRAC_PI_4) * 8.)).abs() < 1e-6,
        "{v}"
    );
}

#[test]
fn curve_pick_hits_the_drawn_long_line_between_old_samples_at_zoom() {
    let mut doc = Document::default();
    let curve = Curve::Line { a: [0.; 3], b: [1000., 0., 0.] };
    doc.sketch(vec![curve]).unwrap();
    let camera = Camera {
        yaw: 0.,
        pitch: std::f32::consts::FRAC_PI_2,
        focus: Some(([502.5, 0., 0.], 20.)),
        ..Camera::default()
    };
    let view = View::new(doc.bodies(), &camera, 1.);
    let viewport = [1000., 1000.];
    let t = 0.5025; // Exactly between old picker samples at .5 and .505.
    let [x, y] = cursor(view, curve.at(t));
    let pos = [x, y + 8. * 2. / viewport[1]];
    let old_distance = (0..=200).map(|k| {
        let [a, b] = cursor(view, curve.at(f64::from(k) / 200.));
        ((a - pos[0]) * viewport[0] * 0.5).hypot((b - pos[1]) * viewport[1] * 0.5)
    }).fold(f32::INFINITY, f32::min);
    assert!(old_distance > 9., "old sampler missed by {old_distance} pixels");
    let (index, picked) = curve_near(pos, view, &doc, viewport).unwrap();
    assert_eq!(index, 0);
    assert!((picked - t).abs() < 1e-6, "{picked}");
    assert!(curve_near([x, y + 9.1 * 2. / viewport[1]], view, &doc, viewport).is_none());

    // Ordinary view remains selectable, and hidden/locked layers stay unpickable.
    let ordinary = View::new(doc.bodies(), &Camera {
        focus: Some(([500., 0., 0.], 500.)),
        ..camera
    }, 1.);
    let pos = cursor(ordinary, curve.at(0.4));
    assert!((curve_near(pos, ordinary, &doc, viewport).unwrap().1 - 0.4).abs() < 1e-6);
    doc.layer_mut(cad_model::SKETCH_LAYER).unwrap().locked = true;
    assert!(curve_near(pos, ordinary, &doc, viewport).is_none());
    doc.layer_mut(cad_model::SKETCH_LAYER).unwrap().locked = false;
    doc.layer_mut(cad_model::SKETCH_LAYER).unwrap().visible = false;
    assert!(curve_near(pos, ordinary, &doc, viewport).is_none());
}

#[test]
fn curve_pick_follows_the_visible_circle_chord() {
    let mut doc = Document::default();
    let curve = Curve::Circle { centre: [0.; 3], normal: [0., 0., 1.], radius: 1000. };
    doc.sketch(vec![curve]).unwrap();
    let samples = curve.samples();
    let point = [0, 1, 2].map(|i| (samples[0][i] + samples[1][i]) * 0.5);
    let camera = Camera {
        yaw: 0., pitch: std::f32::consts::FRAC_PI_2,
        focus: Some((point, 5.)), ..Camera::default()
    };
    let view = View::new(doc.bodies(), &camera, 1.);
    let (index, t) = curve_near(cursor(view, point), view, &doc, [1000., 1000.]).unwrap();
    assert_eq!(index, 0);
    assert!((t - 0.5 / (samples.len() - 1) as f64).abs() < 1e-6);
}

#[test]
fn curve_pick_returns_world_parameter_under_perspective() {
    let mut doc = Document::default();
    let curve = Curve::Line { a: [-50., 0., 0.], b: [50., 0., 80.] };
    doc.sketch(vec![curve]).unwrap();
    let camera = Camera {
        yaw: 0.,
        pitch: std::f32::consts::FRAC_PI_2,
        perspective: true,
        focus: Some(([0., 0., 40.], 100.)),
        ..Camera::default()
    };
    let view = View::new(doc.bodies(), &camera, 1.);
    let t = 0.37;
    let (index, picked) = curve_near(cursor(view, curve.at(t)), view, &doc, [1000., 1000.]).unwrap();
    assert_eq!(index, 0);
    assert!((picked - t).abs() < 1e-6, "{picked}");
}

#[test]
fn trim_round_corners_and_drag_handles() {
    let mut doc = Document::default();
    // A plus sign: one horizontal line crossed by a vertical one.
    doc.sketch(vec![Curve::Line {
        a: [0., 0., 0.],
        b: [20., 0., 0.],
    }])
    .unwrap();
    doc.sketch(vec![Curve::Line {
        a: [10., -5., 0.],
        b: [10., 5., 0.],
    }])
    .unwrap();
    assert_eq!(crossings(&doc, 0), vec![0.5]);
    // Trimming the right half leaves the left half.
    let pieces = trim_pieces(&doc, 0, 0.8).unwrap();
    assert_eq!(
        pieces,
        vec![Curve::Line {
            a: [0., 0., 0.],
            b: [10., 0., 0.]
        }]
    );
    doc.replace_curves(vec![(0, pieces)]).unwrap();
    // A circle crossed twice keeps the arc on the far side of the click.
    doc.sketch(vec![Curve::Circle {
        centre: [10., 0., 0.],
        normal: [0., 0., 1.],
        radius: 3.,
    }])
    .unwrap();
    let circle = doc.curves().len() - 1;
    assert_eq!(crossings(&doc, circle).len(), 2);
    let arc = trim_pieces(&doc, circle, 0.0).unwrap();
    assert!(matches!(arc[0], Curve::Arc { .. }), "{arc:?}");
    assert!(doc.undo());

    // Round the corner of an L made of two lines.
    let mut doc = Document::default();
    doc.sketch(vec![
        Curve::Line {
            a: [0., 10., 0.],
            b: [0., 0., 0.],
        },
        Curve::Line {
            a: [0., 0., 0.],
            b: [10., 0., 0.],
        },
    ])
    .unwrap();
    let view = View::new(&[], &Camera::default(), 1.5);
    let at = cursor(view, [0., 0., 0.]);
    let swaps = round_corner(at, view, &doc, VIEWPORT, 2.).unwrap();
    doc.replace_curves(swaps).unwrap();
    assert_eq!(doc.curves().len(), 3);
    let Some(Curve::Arc { centre, .. }) =
        doc.curves().iter().find(|c| matches!(c, Curve::Arc { .. }))
    else {
        panic!("{:?}", doc.curves())
    };
    assert!(distance(*centre, [2., 2., 0.]) < 1e-9);
    // The trimmed lines and the arc still form one connected chain.
    let ends: Vec<Point> = doc
        .curves()
        .iter()
        .flat_map(|c| {
            let (a, b) = c.ends().unwrap();
            [a, b]
        })
        .collect();
    assert!(ends.iter().any(|p| distance(*p, [0., 2., 0.]) < 1e-9));
    assert!(ends.iter().any(|p| distance(*p, [2., 0., 0.]) < 1e-9));
    assert!(round_corner(at, view, &doc, VIEWPORT, 50.).is_err());

    // Dragging the shared end of two lines moves both.
    let mut doc = Document::default();
    doc.sketch(vec![
        Curve::Line {
            a: [0., 0., 0.],
            b: [5., 0., 0.],
        },
        Curve::Line {
            a: [5., 0., 0.],
            b: [5., 5., 0.],
        },
    ])
    .unwrap();
    let swaps = handle_swaps(&doc, 0, 1, [5., 0., 0.], [6., 1., 0.]);
    assert_eq!(swaps.len(), 2);
    doc.replace_curves(swaps).unwrap();
    assert_eq!(doc.curves()[1].ends().unwrap().0, [6., 1., 0.]);
    assert!(doc.undo());
    assert_eq!(doc.curves()[0].ends().unwrap().1, [5., 0., 0.]);
}

#[test]
fn perspective_pan_section_and_box_select() {
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::default();
    doc.add(Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap());
    doc.add(Body::extrude_rectangle([40., 0., 0.], 10., 10., 8.).unwrap());
    // Picking stays exact with a perspective, panned view.
    let camera = Camera {
        perspective: true,
        pan: [0.2, -0.1],
        ..Camera::default()
    };
    let view = View::new(doc.bodies(), &camera, 1.5);
    let p = [7., 3., 0.];
    let hit = view.on_xy(cursor(view, p)).unwrap();
    assert!(
        (hit[0] - 7.).abs() < 1e-4 && (hit[1] - 3.).abs() < 1e-4,
        "{hit:?}"
    );
    // Section across X keeps the low side of everything.
    let shown = sectioned(
        doc.ids().zip(doc.bodies().iter().cloned()).collect(),
        0,
        None,
        false,
        &kernel,
    );
    assert_eq!(shown.len(), 1, "the far body is cut away completely");
    // Cut 5 mm in, keeping the high side instead: 15 of the left block's 20 mm.
    let flipped = sectioned(
        doc.ids().zip(doc.bodies().iter().cloned()).collect(),
        0,
        Some(5.),
        true,
        &kernel,
    );
    assert_eq!(flipped.len(), 2, "the far body stays whole");
    let v = kernel
        .evaluate(&shown[0].1)
        .as_ref()
        .as_ref()
        .unwrap()
        .facts
        .volume;
    assert!((v - 1600.).abs() < 1e-6, "{v}");
    // A box around the left block selects only it.
    let flat = View::new(doc.bodies(), &Camera::default(), 1.5);
    let (a, b) = (cursor(flat, [-1., -1., 0.]), cursor(flat, [21., 11., 8.]));
    let (lo, hi) = (
        [a[0].min(b[0]), a[1].min(b[1])],
        [a[0].max(b[0]), a[1].max(b[1])],
    );
    let displayed = project_bodies(doc.ids().zip(doc.bodies()), &kernel, flat, None);
    let picked = bodies_in_box(lo, hi, &displayed, &doc);
    assert_eq!(picked, vec![doc.ids().next().unwrap()]);
}

#[test]
fn box_select_follows_pose_and_cutaway_in_gpu_and_xray() {
    let kernel = Kernel::default();
    let mut doc = Document::from_bodies(vec![
        Body::new([0.; 3], [8.; 3]).unwrap(),
        Body::new([-20., 0., 0.], [8.; 3]).unwrap(),
    ]);
    let moving = doc.id_at(0).unwrap();
    let fixed = doc.id_at(1).unwrap();
    let camera = Camera {
        yaw: 0.,
        pitch: std::f32::consts::FRAC_PI_2,
        focus: Some(([0.; 3], 50.)),
        ..Camera::default()
    };
    let flat = View::new(doc.bodies(), &camera, 1.);
    let posed = flat.posed(glam::DMat3::IDENTITY, glam::DVec3::X * 20.);
    let box_near = |view, world| {
        let [x, y] = cursor(view, world);
        ([x - 0.01, y - 0.01], [x + 0.01, y + 0.01])
    };
    let (old_lo, old_hi) = box_near(flat, [0.; 3]);
    let (new_lo, new_hi) = box_near(posed, [0.; 3]);
    let (fixed_lo, fixed_hi) = box_near(flat, [-20., 0., 0.]);
    let mut shown = camera::project_scene(
        doc.ids().zip(doc.bodies()), &kernel,
        |id| if id == moving { posed } else { flat }, &[], None,
    );
    for cpu in [false, true] {
        if cpu { shown.move_to_cpu(|_| true); }
        assert!(bodies_in_box(old_lo, old_hi, &shown, &doc).is_empty());
        assert_eq!(bodies_in_box(new_hi, new_lo, &shown, &doc), vec![moving]);
        assert_eq!(bodies_in_box(fixed_lo, fixed_hi, &shown, &doc), vec![fixed]);
        doc.layer_mut(0).unwrap().locked = true;
        assert!(bodies_in_box(new_lo, new_hi, &shown, &doc).is_empty());
        doc.layer_mut(0).unwrap().locked = false;
        doc.layer_mut(0).unwrap().visible = false;
        assert!(bodies_in_box(new_lo, new_hi, &shown, &doc).is_empty());
        doc.layer_mut(0).unwrap().visible = true;
    }

    // A real section cut removes the far-right body entirely. Its document
    // recipe still exists, and must not leak back into selection.
    let cut = sectioned(doc.ids().zip(doc.bodies().iter().cloned()).collect(),
        0, Some(-8.), false, &kernel);
    assert_eq!(cut.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![fixed]);
    let mut shown = project_bodies(cut.iter().map(|(id, body)| (*id, body)), &kernel, flat, None);
    for cpu in [false, true] {
        if cpu { shown.move_to_cpu(|_| true); }
        assert!(bodies_in_box(old_lo, old_hi, &shown, &doc).is_empty());
        assert_eq!(bodies_in_box(fixed_lo, fixed_hi, &shown, &doc), vec![fixed]);
    }
}

#[test]
fn max_rounds_both_rims_until_the_strip_is_gone() {
    let kernel = crate::test_engine::kernel();
    for chamfer in [false, true] {
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 30., 20., 10.).unwrap());
        let id = doc.ids().next().unwrap();
        let edges = cad_plop::Plop::edges(&kernel, &doc.bodies()[0]).unwrap();
        // The front face's top and bottom rims, along X at y = 0.
        let rim = |z: f64| {
            let e = edges
                .iter()
                .find(|e| {
                    let (a, b) = (e.points[0], e.points[e.points.len() - 1]);
                    a[1].abs() < 1e-9 && b[1].abs() < 1e-9 && a[2] == z && b[2] == z
                })
                .unwrap();
            EdgePick::from_edge(id, e)
        };
        let mut model = Modeling::default();
        if chamfer {
            model.chamfer();
            model.chamfer_distance = 5.;
        } else {
            model.fillet();
            model.radius = 5.;
        }
        model.tool = Tool::Fillet {
            edge: rim(10.),
            hover: None,
        };
        model.more_edges = vec![rim(0.)];
        // 5 mm on both rims is the exact meeting, which the kernel refuses.
        let (_, typed) = model.candidate(&doc).unwrap();
        assert!(kernel.evaluate(&typed.unwrap()).is_err());
        model.apply_max(&doc, &kernel);
        let (typed, max) = model.max_applied.unwrap();
        assert_eq!(typed, 5.);
        assert_eq!(model.size(), max);
        assert!(max < 5. && 5. - max < 1e-4, "{max}");
        let (_, rounded) = model.candidate(&doc).unwrap();
        let rounded = rounded.unwrap();
        let strip = kernel
            .flat_strip(&doc.bodies()[0], &rounded, &model.fillet_edges().unwrap().1)
            .unwrap();
        assert!(strip < 2e-4, "{strip}");
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert!(kernel.evaluate(&doc.bodies()[0]).is_ok());
    }
}

#[test]
fn length_fields_show_the_exact_value() {
    assert_eq!(exact_mm(4.999998435), "4.999998435");
    assert_eq!(exact_mm(5.), "5");
    assert_eq!(exact_mm(4.95), "4.95");
    assert_eq!(exact_mm(-0.), "0");
}

#[test]
fn offset_outline_adds_a_grown_copy_as_a_new_sketch() {
    let mut doc = Document::default();
    let corners = [[0., 0., 0.], [20., 0., 0.], [20., 10., 0.], [0., 10., 0.]];
    doc.sketch(
        (0..4)
            .map(|i| Curve::Line {
                a: corners[i],
                b: corners[(i + 1) % 4],
            })
            .collect(),
    )
    .unwrap();
    let mut model = Modeling::default();
    model.outline_tool();
    model.outline = closed_loops(&doc.visible_curves()).into_iter().next();
    model.tool = Tool::OffsetOutline { picked: true };
    model.outline_distance = 3.;
    model.commit_outline(&mut doc);
    assert!(model.error.is_none(), "{:?}", model.error);
    assert_eq!(
        model.status.as_deref(),
        Some("Added an outline 3 mm outside")
    );
    let mut areas: Vec<f64> = closed_loops(&doc.visible_curves())
        .iter()
        .map(|p| p.area())
        .collect();
    areas.sort_by(f64::total_cmp);
    let grown = 26. * 16. - (4. - std::f64::consts::PI) * 9.;
    assert!(
        (areas[0] - 200.).abs() < 1e-9 && (areas[1] - grown).abs() < 0.3,
        "{areas:?}"
    );
    // Shrinking too far leaves the document alone and says why.
    model.outline = closed_loops(&doc.visible_curves()).into_iter().next();
    model.tool = Tool::OffsetOutline { picked: true };
    model.outline_distance = -50.;
    model.commit_outline(&mut doc);
    assert!(matches!(model.outline_result(), Some(Err(_))));
    assert_eq!(closed_loops(&doc.visible_curves()).len(), 2);
}

#[test]
fn rectangle_on_a_face_makes_a_new_body_on_it() {
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::default();
    doc.add(Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap());
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let shown = display(&doc, &kernel, view);
    let mut model = Modeling::default();
    model.rectangle();
    for p in [[5., 2., 8.], [15., 8., 8.]] {
        let at = cursor(view, p);
        model.hover(at, view, &shown, &doc, &kernel, VIEWPORT, 10.);
        // The click marker sits on the face, where the click will land.
        let landing = model.snapped.as_ref().unwrap().1.point;
        assert!((landing[2] - 8.).abs() < 1e-9, "{landing:?}");
        model.press(at, view, &shown, &mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
    }
    let Tool::SketchExtrude { distance, .. } = &mut model.tool else {
        panic!("expected the extrude step")
    };
    *distance = 3.;
    model.commit(&mut doc, &kernel);
    assert_eq!(doc.bodies().len(), 2);
    let new = &doc.bodies()[1];
    let v = kernel.evaluate(new).as_ref().as_ref().unwrap().facts.volume;
    assert!((v - 180.).abs() < 1e-6, "{v}");
    let (low, high) = new.bounds();
    assert!((low[2] - 8.).abs() < 1e-9 && (high[2] - 11.).abs() < 1e-9);
}

#[test]
fn a_draft_typed_as_a_distance_moves_the_far_end_that_far() {
    assert!((draft_shift(draft_angle_for(2., 40.), 40.) - 2.).abs() < 1e-12);
    assert!((draft_angle_for(-2., 40.) + 2.862405226).abs() < 1e-6);
    // A 20 × 40 × 8 block: tilt its +X wall about the Y = 0 end so the
    // far end (Y = 40) moves 2 mm. That cuts or adds a 2 × 40 × 8 wedge.
    let kernel = crate::test_engine::kernel();
    let block = Body::extrude_rectangle([0.; 3], 20., 40., 8.).unwrap();
    let volume = |b: &Body| kernel.evaluate(b).as_ref().as_ref().unwrap().facts.volume;
    let before = volume(&block);
    let span = 40.;
    let drafted = block
        .drawn()
        .with_feature(Feature::Draft {
            point: [20., 20., 4.],
            normal: [1., 0., 0.],
            direction: [0., 1., 0.],
            neutral: [0., 0., 0.],
            angle: draft_angle_for(2., span),
        })
        .unwrap();
    let wedge = 0.5 * 2. * 40. * 8.;
    assert!(((volume(&drafted) - before).abs() - wedge).abs() < 1e-3, "{}", volume(&drafted) - before);
}

#[test]
fn blind_round_hole_tool_exposes_flat_bottom_pocket_option() {
    fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let mut doc = Document::default();
        let kernel = Kernel::with_engine(engine);
        let original = Body::extrude_rectangle([0.; 3], 30., 20., 6.).unwrap();
        doc.add(original.clone());
        let id = doc.ids().next().unwrap();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        model.press(cursor(view, [15., 10., 6.]), view, &shown, &mut doc, &kernel);
        assert!(matches!(model.tool, Tool::Hole(_)));
        let ctx = egui::Context::default();
        let frame = |model: &mut Modeling, doc: &mut Document, events: Vec<egui::Event>| {
            let mut error = None;
            let output = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 700.))),
                events, ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| { error = model.controls(ui, doc, &kernel); });
            });
            (output, error)
        };
        let click = |model: &mut Modeling, doc: &mut Document, label: &str| {
            let out = frame(model, doc, vec![]).0;
            let pos = out.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap_or_else(|| panic!("Missing control: {label}"));
            let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(model, doc, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(model, doc, vec![press(false)])
        };
        // Existing default through-hole remains intact.
        assert!(!model.blind_hole && model.insert.is_none());
        click(&mut model, &mut doc, "Blind round hole");
        assert!(model.blind_hole && model.insert.is_none());
        model.diameter = 6.3;
        model.blind_depth = 4.2;
        model.blind_allowance = 1.;
        let (out, error) = frame(&mut model, &mut doc, vec![]);
        assert!(error.is_none(), "{engine:?} {error:?}");
        assert!(out.shapes.iter().any(|s| find(&s.shape, "Pocket depth").is_some()));
        assert!(out.shapes.iter().any(|s| find(&s.shape, "Material allowance (sides/back)").is_some()));
        let expected = 30. * 20. * 6. - std::f64::consts::PI * 3.15_f64.powi(2) * 4.2;
        let preview = model.preview(&doc, &kernel);
        assert_eq!(preview.len(), 1);
        let cut = &preview[0].1;
        let evaluated = kernel.evaluate(cut);
        let actual = evaluated.as_ref().as_ref().unwrap();
        println!("{engine:?} Ø6.3×4.2 pocket: {:.6} mm³; expected {expected:.6}", actual.facts.volume);
        assert!(actual.facts.valid && actual.mesh.manifold && actual.facts.solids == 1);
        assert!((actual.facts.volume - expected).abs() < 1e-5);
        assert_eq!(&doc.bodies()[0], &original);
        let depth = doc.history_depth();
        let booleans = kernel.booleans();
        assert_eq!(model.preview(&doc, &kernel), preview);
        assert_eq!(kernel.booleans(), booleans, "same pocket/guard reuses the exact kernel cache");
        // Too deep for the 1mm floor allowance: fail preview and Apply.
        model.blind_depth = 5.1;
        let (out, error) = frame(&mut model, &mut doc, vec![]);
        assert!(error.unwrap().contains("Not enough material"));
        assert!(out.shapes.iter().all(|s| find(&s.shape, "Apply").is_none()));
        assert_eq!(model.preview(&doc, &kernel)[0].1, original);
        model.commit(&mut doc, &kernel);
        assert!(model.error.as_deref().unwrap().contains("Not enough material"));
        assert_eq!(doc.history_depth(), depth);
        model.blind_depth = 6.1; // actual back breakthrough.
        model.commit(&mut doc, &kernel);
        assert!(model.error.as_deref().unwrap().contains("Not enough material"));
        assert_eq!(doc.history_depth(), depth);
        model.blind_depth = 4.2;
        let Tool::Hole(place) = &mut model.tool else { panic!("hole placement"); };
        let uv = place.uv;
        place.uv[0] = 3.4; // hole itself fits, but side allowance does not.
        assert_eq!(model.preview(&doc, &kernel)[0].1, original);
        model.commit(&mut doc, &kernel);
        assert!(model.error.as_deref().unwrap().contains("Not enough material"));
        assert_eq!(doc.history_depth(), depth);
        let Tool::Hole(place) = &mut model.tool else { panic!("hole placement"); };
        place.uv[0] = 2.; // actual side breakthrough.
        model.commit(&mut doc, &kernel);
        assert!(model.error.as_deref().unwrap().contains("Not enough material"));
        assert_eq!(doc.history_depth(), depth);
        let Tool::Hole(place) = &mut model.tool else { panic!("hole placement"); };
        place.uv = uv;
        // Invalid dimensions/allowance never produce a preview or Apply.
        model.blind_allowance = f64::NAN;
        model.commit(&mut doc, &kernel);
        assert!(model.error.as_deref().unwrap().contains("positive material allowance"));
        assert_eq!(doc.history_depth(), depth);
        model.blind_allowance = 1.;
        click(&mut model, &mut doc, "Apply");
        assert_eq!(doc.bodies()[0], *cut);
        assert_eq!(doc.ids().next(), Some(id));
        assert_eq!(doc.history_depth(), depth + 1);
        assert!(model.status.as_deref().unwrap().starts_with("Blind round hole"));
        assert!(doc.undo());
        assert_eq!(doc.bodies()[0], original);
        assert!(doc.redo());
        assert_eq!(doc.bodies()[0], *cut);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(reopened.bodies(), doc.bodies());
        assert!((kernel.evaluate(&reopened.bodies()[0]).as_ref().as_ref().unwrap().facts.volume - expected).abs() < 1e-5);
        // Through and insert modes still selected explicitly and exclusively.
        model.hole();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        model.press(cursor(view, [22., 10., 6.]), view, &shown, &mut doc, &kernel);
        click(&mut model, &mut doc, "Heat-set insert");
        assert!(model.insert.is_some() && !model.blind_hole);
        click(&mut model, &mut doc, "Through-hole");
        assert!(model.insert.is_none() && !model.blind_hole);
        model.cancel();
        assert_eq!(doc.history_depth(), depth + 1);
    }
}

#[test]
fn blind_round_hole_accepts_export_equivalent_gridhaus_wall() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let source = crate::gridhaus::template().bodies()[0].clone();
        let mut doc = Document::from_bodies(vec![source.clone()]);
        let checked = kernel.evaluate(&source);
        let actual = checked.as_ref().as_ref().unwrap();
        assert!(actual.facts.valid && !actual.mesh.manifold && actual.mesh.checked_print_triangles().is_some());
        assert!(cad_io::prepare_stl(&doc, &kernel).is_ok() && cad_io::write_3mf(&doc, &kernel).is_ok());
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        model.press(cursor(view, [60., 100., 80.]), view, &shown, &mut doc, &kernel);
        let Tool::Hole(place) = model.tool else { panic!("expected actual top face pick"); };
        assert_eq!(place.plane.normal, [0.,0.,1.]);
        model.blind_hole = true;
        model.diameter = 6.3; model.blind_depth = 4.2; model.blind_allowance = 1.;
        let history = doc.history_depth();
        let preview = model.preview(&doc, &kernel);
        assert!(preview[0].1 != source, "{engine:?} raw seam caused valid pocket refusal");
        let expected = actual.facts.volume - std::f64::consts::PI * 3.15_f64.powi(2) * 4.2;
        let evaluated = kernel.evaluate(&preview[0].1);
        let cut = evaluated.as_ref().as_ref().unwrap();
        assert!(cut.facts.valid && cut.mesh.checked_print_triangles().is_some());
        assert!((cut.facts.volume - expected).abs() < 1e-5);
        let imported = Body::imported_mesh([[[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]]]).unwrap();
        assert!(super::blind_hole::validate(&kernel, &imported, &preview[0].1, place, 6.3, 4.2, 1.).unwrap_err().contains("editable CAD"));
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{engine:?} {:?}", model.error);
        assert_eq!(doc.bodies()[0], preview[0].1);
        assert_eq!(doc.history_depth(), history+1);
        assert!(cad_io::prepare_stl(&doc, &kernel).is_ok() && cad_io::write_3mf(&doc, &kernel).is_ok());
        let cut_body=doc.bodies()[0].clone();
        assert!(doc.undo()); assert_eq!(doc.bodies()[0],source);
        assert!(doc.redo()); assert_eq!(doc.bodies()[0],cut_body);
    }
}

#[test]
fn blind_round_hole_side_face_and_internal_void_are_checked() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let block = Body::extrude_rectangle([0.; 3], 6., 20., 30.).unwrap();
        let void = Body::extrude_rectangle([1.8, 8., 12.], 2., 4., 6.).unwrap();
        let hollow = block.drawn().with_feature(Feature::Boolean {
            op: BooleanOp::Subtract, body: Box::new(void),
        }).unwrap();
        for (source, fits) in [(block.clone(), true), (hollow, false)] {
            let mut doc = Document::default();
            doc.add(source.clone());
            let camera = Camera {
                yaw: -std::f32::consts::FRAC_PI_2, pitch: 0.2, zoom: 1., ..Camera::default()
            };
            let view = View::new(doc.bodies(), &camera, 1.5);
            let shown = display(&doc, &kernel, view);
            let mut model = Modeling::default();
            model.hole();
            model.press(cursor(view, [6., 10., 15.]), view, &shown, &mut doc, &kernel);
            let Tool::Hole(place) = model.tool else { panic!("side hole expected"); };
            assert_eq!(place.plane.normal, [1., 0., 0.]);
            model.blind_hole = true;
            model.diameter = 6.3;
            model.blind_depth = 4.2;
            model.blind_allowance = 1.;
            let before = doc.history_depth();
            let preview = model.preview(&doc, &kernel);
            if fits {
                let expected = 6. * 20. * 30. - std::f64::consts::PI * 3.15_f64.powi(2) * 4.2;
                assert!((kernel.evaluate(&preview[0].1).as_ref().as_ref().unwrap().facts.volume - expected).abs() < 1e-5);
                model.commit(&mut doc, &kernel);
                assert!(model.error.is_none(), "{engine:?} {:?}", model.error);
                assert_eq!(doc.bodies()[0], preview[0].1);
                assert_eq!(doc.history_depth(), before + 1);
            } else {
                assert_eq!(preview[0].1, source);
                model.commit(&mut doc, &kernel);
                assert!(model.error.as_deref().unwrap().contains("Not enough material"), "{engine:?} {:?}", model.error);
                assert_eq!(doc.bodies()[0], source);
                assert_eq!(doc.history_depth(), before);
            }
        }
    }
}

#[test]
fn blind_round_hole_refuses_stale_face_and_hidden_source() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let mut doc = Document::default();
        let source = Body::extrude_rectangle([0.; 3], 30., 20., 6.).unwrap();
        doc.add(source.clone());
        let id = doc.ids().next().unwrap();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        model.press(cursor(view, [15., 10., 6.]), view, &shown, &mut doc, &kernel);
        model.blind_hole = true;
        model.diameter = 6.3;
        model.blind_depth = 4.2;
        let Tool::Hole(place) = model.tool else { panic!("hole placement"); };
        assert_eq!(place.centre()[2], 6.);
        let grown = Body::extrude_rectangle([0.; 3], 30., 20., 8.).unwrap();
        doc.modify(id, grown.clone()).unwrap();
        let before = doc.history_depth();
        // The obsolete plane is now inside the solid. A full cylinder cut
        // would create an internal void, not a hole on the current face.
        let raw = model.candidate(&doc).unwrap().1.unwrap();
        assert!(kernel.evaluate(&raw).as_ref().as_ref().is_ok());
        assert_eq!(model.preview(&doc, &kernel)[0].1, grown);
        model.commit(&mut doc, &kernel);
        assert!(model.error.as_deref().unwrap().contains("picked planar face"));
        assert_eq!(doc.history_depth(), before);
        assert!(doc.undo());
        assert_eq!(doc.bodies()[0], source);
        assert_ne!(model.preview(&doc, &kernel)[0].1, source, "restored face makes pocket available");
        let mut info = doc.body_info(id);
        info.visible = false;
        doc.set_body_info(id, info);
        let before = doc.history_depth();
        assert_eq!(model.preview(&doc, &kernel)[0].1, source);
        model.commit(&mut doc, &kernel);
        assert!(model.error.as_deref().unwrap().contains("visible, unlocked"));
        assert_eq!(doc.history_depth(), before);
    }
}

#[test]
fn heat_set_insert_warning_tracks_same_id_geometry_and_rejects_invalid_source() {
    fn has_text(shape: &egui::Shape, text: &str) -> bool {
        match shape {
            egui::Shape::Text(t) => t.galley.job.text.contains(text),
            egui::Shape::Vec(shapes) => shapes.iter().any(|s| has_text(s, text)),
            _ => false,
        }
    }
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let mut doc = Document::default();
        let thick = Body::extrude_rectangle([0.; 3], 30., 20., 12.).unwrap();
        doc.add(thick.clone());
        let id = doc.ids().next().unwrap();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        model.press(cursor(view, [15., 10., 12.]), view, &shown, &mut doc, &kernel);
        let Tool::Hole(place) = model.tool else { panic!("hole placement"); };
        model.insert = Some(cad_fit::inserts::DEFAULT);
        model.insert_hole = 4.;
        let first = model.insert_wall(&doc, &kernel, place).unwrap();
        assert!((first.room - 12.).abs() < 1e-9);
        assert!(!model.insert_too_thin(&doc, &kernel));
        // Keep the same ID and picked top face at z12; reduce material behind
        // it from 12 to 6mm.
        let thin = Body::extrude_rectangle([0., 0., 6.], 30., 20., 6.).unwrap();
        doc.modify(id, thin.clone()).unwrap();
        let now = model.insert_wall(&doc, &kernel, place).unwrap();
        println!("{engine:?}: same-ID wall room {:.1}→{:.1}mm", first.room, now.room);
        assert!((now.room - 6.).abs() < 1e-9);
        assert!(model.insert_too_thin(&doc, &kernel));
        let ctx = egui::Context::default();
        let frame = |model: &mut Modeling, doc: &mut Document| {
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 700.))),
                ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| { model.controls(ui, doc, &kernel); }); })
        };
        let before = doc.history_depth();
        let output = frame(&mut model, &mut doc);
        assert!(output.shapes.iter().any(|s| has_text(&s.shape, "The part is only 6.0 mm thick here")));
        assert_eq!(doc.history_depth(), before);
        let invalid = thin.drawn().with_feature(Feature::Boolean {
            op: BooleanOp::Union,
            body: Box::new(Body::extrude_rectangle([60., 0., 0.], 5., 5., 5.).unwrap()),
        }).unwrap();
        assert!(kernel.evaluate(&invalid).as_ref().is_err());
        doc.modify(id, invalid).unwrap();
        let before = doc.history_depth();
        let output = frame(&mut model, &mut doc);
        assert!(model.insert_wall(&doc, &kernel, place).is_none());
        assert!(!model.insert_too_thin(&doc, &kernel));
        assert!(output.shapes.iter().any(|s| has_text(&s.shape, "Wall estimate unavailable")));
        assert!(output.shapes.iter().all(|s| !has_text(&s.shape, "of plastic around it")));
        assert_eq!(doc.history_depth(), before);
        assert!(doc.undo());
        assert!((model.insert_wall(&doc, &kernel, place).unwrap().room - 6.).abs() < 1e-9);
        assert!(doc.undo());
        assert!((model.insert_wall(&doc, &kernel, place).unwrap().room - 12.).abs() < 1e-9);
    }
}

#[test]
fn heat_set_insert_warning_measures_actual_gridhaus_seam_safe_wall() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let source = crate::gridhaus::template().bodies()[0].clone();
        let mut doc = Document::from_bodies(vec![source]);
        let actual = kernel.evaluate(&doc.bodies()[0]);
        let actual = actual.as_ref().as_ref().unwrap();
        assert!(actual.facts.valid && !actual.mesh.manifold && actual.mesh.checked_print_triangles().is_some());
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default(); model.hole();
        model.press(cursor(view, [60.,100.,80.]), view, &shown, &mut doc, &kernel);
        let Tool::Hole(place) = model.tool else { panic!("expected actual top face"); };
        assert_eq!(place.plane.normal, [0.,0.,1.]);
        model.insert = Some(cad_fit::inserts::DEFAULT); model.insert_hole = 4.;
        let history = doc.history_depth();
        let check = model.insert_wall(&doc, &kernel, place).expect("valid export-equivalent GRIDHAUS must provide wall advice");
        assert!((check.room - 6.).abs() < 1e-6);
        assert_eq!(model.insert_wall(&doc, &kernel, place), Some(check));
        assert!(model.insert_too_thin(&doc, &kernel));
        let ctx = egui::Context::default();
        let output = ctx.run(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.,700.))), ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { model.controls(ui, &mut doc, &kernel); });
        });
        fn has(shape: &egui::Shape) -> bool { match shape {
            egui::Shape::Text(t) => t.galley.job.text.contains("The part is only 6.0 mm thick here"),
            egui::Shape::Vec(s) => s.iter().any(has), _ => false,
        } }
        assert!(output.shapes.iter().any(|s| has(&s.shape)));
        assert_eq!(doc.history_depth(), history);
    }
}

#[test]
fn heat_set_insert_warning_tracks_drill_direction_at_same_point() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 30., 20., 12.).unwrap());
        let id = doc.ids().next().unwrap();
        let mut model = Modeling::default();
        model.insert = Some(cad_fit::inserts::DEFAULT);
        model.insert_hole = 4.;
        let centre = [0., 10., 12.];
        let top = HolePlacement::new(id, Plane { origin: centre, normal: [0., 0., 1.] }, centre, None);
        let side = HolePlacement::new(id, Plane { origin: centre, normal: [-1., 0., 0.] }, centre, None);
        assert_eq!(top.centre(), side.centre());
        let a = model.insert_wall(&doc, &kernel, top).unwrap();
        let b = model.insert_wall(&doc, &kernel, side).unwrap();
        println!("{engine:?}: same-point drill direction room {:.1}→{:.1}mm", a.room, b.room);
        assert!((a.room - 12.).abs() < 1e-9);
        assert!((b.room - 30.).abs() < 1e-9);
        assert_eq!(model.insert_wall(&doc, &kernel, side), Some(b));
    }
}

#[test]
fn the_hole_tool_makes_heat_set_insert_holes_and_checks_the_wall() {
    let mut doc = Document::default();
    let kernel = crate::test_engine::kernel();
    doc.add(Body::extrude_rectangle([0.; 3], 30., 20., 12.).unwrap());
    let camera = Camera::default();
    let view = View::new(doc.bodies(), &camera, 1.5);
    let shown = display(&doc, &kernel, view);
    let mut model = Modeling::default();
    model.hole();
    model.press(cursor(view, [15.2, 9.9, 12.]), view, &shown, &mut doc, &kernel);
    let Tool::Hole(place) = model.tool else {
        panic!("no hole placement: {:?}", model.error)
    };
    model.insert = Some(cad_fit::inserts::DEFAULT);
    model.insert_hole = 4.;
    let check = model.insert_wall(&doc, &kernel, place).unwrap();
    assert!((check.wall - 8.).abs() < 0.1, "{check:?}");
    assert!(!model.insert_too_thin(&doc, &kernel));
    assert_eq!(model.readout(&doc).as_deref(), Some("X 15, Y 10 mm · Ø4 · R2 mm"));
    let before = kernel.evaluate(&doc.bodies()[0]).as_ref().as_ref().unwrap().facts.volume;
    model.commit(&mut doc, &kernel);
    assert!(model.error.is_none(), "{:?}", model.error);
    assert_eq!(model.status.as_deref(), Some("Heat-set insert hole for M3 × 5.7"));
    let after = kernel.evaluate(&doc.bodies()[0]).as_ref().as_ref().unwrap().facts.volume;
    let bore = std::f64::consts::PI * 4. * 6.7;
    assert!(before - after > bore * 0.98 && before - after < bore * 1.15);

    // Right by the edge, the check warns.
    model.hole();
    let view = View::new(doc.bodies(), &camera, 1.5);
    let shown = display(&doc, &kernel, view);
    model.press(cursor(view, [2.5, 10., 12.]), view, &shown, &mut doc, &kernel);
    let Tool::Hole(place) = model.tool else {
        panic!("no hole placement: {:?}", model.error)
    };
    model.insert_wall(&doc, &kernel, place).unwrap();
    assert!(model.insert_too_thin(&doc, &kernel));
}

#[test]
fn clicking_the_hole_spot_twice_keeps_it_on_the_top_face() {
    let mut doc = Document::default();
    let kernel = crate::test_engine::kernel();
    doc.add(Body::extrude_rectangle([96., 8., 0.], 12., 12., 12.).unwrap());
    let camera = Camera::default();
    let view = View::new(doc.bodies(), &camera, 1.5);
    let mut model = Modeling::default();
    model.hole();
    model.insert = Some(cad_fit::inserts::DEFAULT);
    for _ in 0..2 {
        let shown = display(&doc, &kernel, view);
        let mut shown = shown;
        // What's on screen while placing is the preview with the hole in it.
        if let Some((id, body)) = model.preview(&doc, &kernel).into_iter().next() {
            shown = project_bodies(std::iter::once((id, &body)), &kernel, view, None);
        }
        model.press(cursor(view, [101.5, 13.5, 12.]), view, &shown, &mut doc, &kernel);
        let Tool::Hole(place) = model.tool else {
            panic!("no hole placement: {:?}", model.error)
        };
        assert_eq!(place.plane.normal, [0., 0., 1.], "{:?}", place.centre());
    }
}

#[test]
fn rectangle_then_extrude_previews_the_whole_prism_from_the_first_move() {
    use cad_model::Tessellator;
    let kernel = crate::test_engine::kernel();
    for (w, h) in [(30., 20.), (-30., 20.), (30., -20.)] {
        for distance in [0.05, 0.5, 5., -5.] {
            let mut doc = Document::default();
            let mut model = Modeling::default();
            let plane = Plane { origin: [0.; 3], normal: [0., 0., 1.] };
            // Sketch rectangle typed or dragged either way, then Extrude.
            model.tool = Tool::SketchRect { plane: Some(plane), start: Some([2., 3., 0.]) };
            model.typed_size = [w, h];
            model.apply_typed(&mut doc, &kernel);
            assert_eq!(doc.curves().len(), 4, "{w} {h}");
            let profile = cad_model::closed_loops(doc.curves()).remove(0);
            model.extrude = Some((profile, None));
            model.tool = Tool::SketchExtrude { anchor: [0.; 2], per_mm: [0., 0.01], distance };
            let preview = model.preview(&doc, &kernel);
            assert_eq!(preview.len(), 1, "a preview body from the first move");
            let body = &preview[0].1;
            let mesh = kernel.shared_mesh(body);
            // A whole box: 12 triangles, 8 corners, every face there.
            let e = kernel.evaluate(body);
            let facts = &e.as_ref().as_ref().unwrap().facts;
            assert!(facts.valid && facts.solids == 1, "{w} {h} {distance}");
            assert_eq!(facts.faces, 6, "{w} {h} {distance}");
            let want = (w * h * distance).abs();
            assert!((facts.volume - want).abs() < 1e-6 * want.max(1.), "{} vs {want}", facts.volume);
            assert!(mesh.triangles.len() >= 12, "{} triangles", mesh.triangles.len());
            let area: f64 = mesh
                .triangles
                .iter()
                .map(|t| {
                    let [a, b, c] = t.map(|i| mesh.vertices[i]);
                    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                    0.5 * (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt()
                })
                .sum();
            let surface = 2. * (w * h).abs() + 2. * (w.abs() + h.abs()) * distance.abs();
            assert!((area - surface).abs() < 1e-6 * surface, "mesh covers {area} of {surface}");
            // Committing makes exactly what was previewed.
            model.commit(&mut doc, &kernel);
            assert!(model.error.is_none(), "{:?}", model.error);
            assert_eq!(doc.bodies().last(), Some(body));
        }
    }
}

fn offset_rectangle_extrusion(kernel: &crate::test_engine::TestKernel) -> (Document, Modeling) {
    let mut doc = Document::default();
    let mut model = Modeling::default();
    let plane = Plane {
        origin: [0.; 3],
        normal: [0., 0., 1.],
    };
    model.tool = Tool::SketchRect {
        plane: Some(plane),
        start: Some([0., -42., 0.]),
    };
    model.typed_size = [16., 16.];
    model.apply_typed(&mut doc, kernel);
    let profile = cad_model::closed_loops(doc.curves()).remove(0);
    model.extrude = Some((profile, None));
    model.tool = Tool::SketchExtrude {
        anchor: [0.; 2],
        per_mm: [0., 0.01],
        distance: 25.,
    };
    (doc, model)
}

#[test]
fn offset_rectangle_extrusion_keeps_visible_preview_faces_inside_depth_range() {
    use cad_model::Tessellator;
    let kernel = crate::test_engine::kernel();
    let (doc, model) = offset_rectangle_extrusion(&kernel);
    let preview = model.preview(&doc, &kernel);
    assert_eq!(preview.len(), 1);
    let mesh = kernel.shared_mesh(&preview[0].1);
    let view = View::new(doc.bodies(), &Camera::default(), 1.5)
        .including_workplane(doc.active_workplane());
    let expanded = model.extrusion_view(view, &preview, &kernel);
    assert_eq!(view.ray([0.2, -0.3]), expanded.ray([0.2, -0.3]));
    let mut visible = 0;
    let mut formerly_clipped = false;
    for &vertex in &mesh.vertices {
        let [x, y, depth] = expanded.project(vertex);
        let old = view.project(vertex);
        assert_eq!([x, y], [old[0], old[1]]);
        let reconstructed = expanded.unproject([x, y], depth);
        let error =
            glam::DVec3::from_array(reconstructed).distance(glam::DVec3::from_array(vertex));
        assert!(error < 1e-4, "projection round-trip error: {error}");
        formerly_clipped |= !(0.0..=1.0).contains(&old[2]);
        if x.abs() < 1. && y.abs() < 1. {
            visible += 1;
            assert!((0.0..=1.0).contains(&depth), "{vertex:?} clips at {depth}");
        }
    }
    assert!(
        visible >= 4,
        "the fixture must show the rectangle in the viewport"
    );
    assert!(
        formerly_clipped,
        "the fixture must exceed the old clipping range"
    );
}

#[test]
#[ignore = "requires a working graphics adapter"]
fn offset_rectangle_extrusion_gpu_renders_previously_clipped_faces() {
    use crate::offscreen::{render_rgba, RenderOptions};
    let kernel = crate::test_engine::kernel();
    let (doc, model) = offset_rectangle_extrusion(&kernel);
    let preview = model.preview(&doc, &kernel);
    let [(id, body)] = preview.as_slice() else {
        panic!("expected one preview body");
    };
    let view = View::new(doc.bodies(), &Camera::default(), 1.5)
        .including_workplane(doc.active_workplane());
    let expanded = model.extrusion_view(view, &preview, &kernel);
    let options = RenderOptions {
        width: 192,
        height: 128,
        background: [0; 4],
        ..RenderOptions::default()
    };
    let coverage = |view| {
        let scene = project_bodies(std::iter::once((*id, body)), &kernel, view, None);
        render_rgba(&scene, &options)
            .unwrap()
            .chunks_exact(4)
            .filter(|pixel| pixel[3] != 0)
            .count()
    };
    let clipped = coverage(view);
    let full = coverage(expanded);
    assert!(
        full > clipped,
        "fixed render shows {full} pixels; clipped shows {clipped}"
    );
}

#[test]
fn mesh_pattern_budget_counts_copies_before_creating_them() {
    let kernel = Kernel::default();
    let mesh = crate::mesh_budget_fixture();
    let doc = Document::from_bodies(vec![mesh; 2]);
    let id = doc.id_at(0).unwrap();
    let mut model = Modeling::default();
    model.pattern(&doc, Some(id), &kernel);
    model.pattern.kind = PatternKind::Row;
    model.pattern.count = 4;
    assert_eq!(model.pattern_copies(&doc, &kernel).unwrap().unwrap().len(), 3);
    model.pattern.kind = PatternKind::Grid;
    model.pattern.count = 3;
    model.pattern.count2 = 2;
    assert!(model.pattern_copies(&doc, &kernel).unwrap().unwrap_err().contains("500,000 STL triangles"));
    model.pattern.join = true;
    assert!(model.pattern_joined(&doc).unwrap().1.unwrap_err().contains("not joined"));
    assert_eq!(doc.bodies().len(), 2);
    assert_eq!(doc.history_depth(), 0);
}

#[test]
fn offset_solid_previews_commits_and_round_trips_the_same_body() {
    let kernel = crate::test_engine::kernel();
    let original = Body::extrude_rectangle([2., 3., 4.], 12., 8., 6.).unwrap();
    let mut doc = Document::from_bodies(vec![original.clone()]);
    let id = doc.id_at(0).unwrap();
    let mut info = doc.body_info(id);
    info.name = "Enclosure blank".into();
    doc.set_body_info(id, info.clone());
    let mut model = Modeling::default();
    model.offset_solid_tool(Some(id));
    let preview = &model.preview(&doc, &kernel)[0].1;
    assert_eq!(preview.size(), [14., 10., 8.]);
    assert_eq!(doc.bodies(), std::slice::from_ref(&original));
    assert_eq!(doc.history_depth(), 0);
    model.apply_typed(&mut doc, &kernel);
    assert_eq!(doc.bodies(), std::slice::from_ref(preview));
    assert_eq!(doc.id_at(0), Some(id));
    assert_eq!(doc.body_info(id), info);
    assert_eq!(doc.history_depth(), 1);
    assert_eq!(doc.steps().0, ["Offset Enclosure blank by +1 mm per side"]);
    assert!(doc.undo());
    assert_eq!(doc.bodies(), [original]);
    assert!(doc.redo());

    let mut saved = Vec::new();
    cad_io::encode(&doc, &mut saved).unwrap();
    let loaded = cad_io::decode(std::str::from_utf8(&saved).unwrap()).unwrap();
    assert_eq!(loaded.bodies(), doc.bodies());
    assert_eq!(loaded.body_info(loaded.id_at(0).unwrap()), info);
}

#[test]
fn offset_solid_preserves_cylinder_geometry_and_refuses_featured_parts() {
    let kernel = crate::test_engine::kernel();
    let circle = Curve::Circle { centre: [4., 2., 3.], normal: [0., 0., 1.], radius: 5. };
    let cylinder = Body::extrude_profile(
        Profile { normal: [0., 0., 1.], curves: vec![circle] }, 8.,
    ).unwrap();
    let cut = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap()
        .with_feature(Feature::Hole {
            centre: [10., 5., 8.], direction: [0., 0., -1.], diameter: 4.,
        }).unwrap();
    let mut doc = Document::from_bodies(vec![cylinder, cut.clone()]);
    let mut model = Modeling::default();
    model.offset_solid_tool(doc.id_at(1));
    model.commit(&mut doc, &kernel);
    assert!(model.error.as_deref().unwrap().contains("holes"));
    assert_eq!(doc.bodies()[1], cut);
    assert_eq!(doc.history_depth(), 0);

    let id = doc.id_at(0).unwrap();
    model.offset_solid_tool(Some(id));
    let Tool::OffsetSolid { distance, .. } = &mut model.tool else { panic!("Offset Solid not active") };
    *distance = -1.;
    model.commit(&mut doc, &kernel);
    let actual = kernel.evaluate(&doc.bodies()[0]);
    let facts = &actual.as_ref().as_ref().unwrap().facts;
    let wanted = 96. * std::f64::consts::PI;
    assert!((facts.volume - wanted).abs() < 1e-7);
    assert!((facts.lower[2] - 4.).abs() < 1e-7 && (facts.upper[2] - 10.).abs() < 1e-7);
    assert!((facts.cylinders[0].radius - 4.).abs() < 1e-7);
}

#[test]
fn pull_then_offset_solid_is_one_undoable_step_that_saves() {
    let kernel = crate::test_engine::kernel();
    let circle = Curve::Circle { centre: [0.; 3], normal: [0., 0., 1.], radius: 5. };
    let cylinder = Body::extrude_profile(
        Profile { normal: [0., 0., 1.], curves: vec![circle] }, 8.,
    ).unwrap();
    let mut doc = Document::from_bodies(vec![cylinder]);
    // Pulling a cylinder's top adds a Push step rather than resizing it.
    pull_face(&mut doc, &kernel, &Camera::default(), [0., 0., 8.], [0., 0., 10.]);
    let pulled = doc.bodies()[0].clone();
    assert!(matches!(pulled.features(), [Feature::Push { .. }]), "{:?}", pulled.features());
    assert_eq!(doc.history_depth(), 1);

    let mut model = Modeling::default();
    model.offset_solid_tool(doc.id_at(0));
    let Tool::OffsetSolid { distance, .. } = &mut model.tool else { panic!("Offset Solid not active") };
    *distance = 1.;
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    assert_eq!(doc.history_depth(), 2);
    let actual = kernel.evaluate(&doc.bodies()[0]);
    let facts = &actual.as_ref().as_ref().unwrap().facts;
    // The pulled cylinder is 10 tall; offsetting by 1 gives radius 6, height 12.
    let pulled_height = 10.;
    let wanted = 36. * std::f64::consts::PI * (pulled_height + 2.);
    assert!((facts.volume - wanted).abs() < 1e-6, "{}", facts.volume);
    assert!((facts.lower[2] + 1.).abs() < 1e-6 && (facts.upper[2] - 11.).abs() < 1e-6);
    assert!((facts.cylinders[0].radius - 6.).abs() < 1e-7);

    let mut bytes = Vec::new();
    cad_io::encode(&doc, &mut bytes).unwrap();
    let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(reopened.bodies(), doc.bodies());

    assert!(doc.undo());
    assert_eq!(doc.bodies()[0], pulled);
}

#[test]
fn offset_outline_can_apply_typed_circle_offset_without_moving_the_centre() {
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::default();
    let centre = [2., 3., 4.];
    let normal = [0., 0., 1.];
    let circle = Curve::Circle { centre, normal, radius: 6. };
    doc.sketch(vec![circle]).unwrap();
    let original = closed_loops(&doc.visible_curves()).into_iter().next().unwrap();
    let mut model = Modeling::default();
    model.outline_tool();
    model.outline = Some(original.clone());
    model.tool = Tool::OffsetOutline { picked: true };
    model.outline_distance = -6.;
    assert!(matches!(model.outline_result(), Some(Err(_))));
    model.apply_typed(&mut doc, &kernel);
    assert_eq!(doc.curves(), [circle]);
    model.outline_distance = 1.25;
    model.apply_typed(&mut doc, &kernel);
    assert_eq!(doc.curves(), [circle, Curve::Circle { centre, normal, radius: 7.25 }]);
    assert!(doc.undo());
    assert_eq!(doc.curves(), [circle]);
}

/// A square profile on the plane z = `z`, from (x0, y0) to (x1, y1).
fn square(x0: f64, y0: f64, x1: f64, y1: f64, z: f64) -> Profile {
    let c = [[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]];
    Profile {
        normal: [0., 0., 1.],
        curves: (0..4).map(|i| Curve::Line { a: c[i], b: c[(i + 1) % 4] }).collect(),
    }
}

/// A 20 x 20 x 10 block, and a 10 x 10 square 10 mm below it, ready to be
/// extruded up by `distance`: at 20 mm the last 10 mm is inside the block.
fn crossing(distance: f64) -> (Document, Modeling, Body) {
    let block = Body::extrude_rectangle([0.; 3], 20., 20., 10.).unwrap();
    let doc = Document::from_bodies(vec![block.clone()]);
    let model = Modeling {
        extrude: Some((square(5., 5., 15., 15., -10.), None)),
        tool: Tool::SketchExtrude { anchor: [0.; 2], per_mm: [0., 0.01], distance },
        ..Modeling::default()
    };
    (doc, model, block)
}

fn facts(kernel: &crate::test_engine::TestKernel, body: &Body) -> cad_occt::ShapeFacts {
    let evaluated = kernel.evaluate(body);
    evaluated.as_ref().as_ref().unwrap().facts.clone()
}

#[test]
fn extrude_operations_choose_what_happens_to_a_crossed_body() {
    let kernel = crate::test_engine::kernel();
    // (operation, bodies after, volume of the changed or new body, its lowest z)
    let cases = [
        (ExtrudeOp::New, 2, 2000., -10.),
        (ExtrudeOp::Join, 1, 5000., -10.),
        (ExtrudeOp::Cut, 1, 3000., 0.),
        (ExtrudeOp::Intersect, 1, 1000., 0.),
    ];
    for (op, count, volume, low) in cases {
        let (mut doc, mut model, block) = crossing(20.);
        model.extrude_op = op;
        let preview = model.preview(&doc, &kernel);
        assert_eq!(preview.len(), count, "{op:?}");
        let shown = preview.last().unwrap().1.clone();
        model.commit(&mut doc, &kernel);
        assert_eq!(model.error, None, "{op:?}");
        assert_eq!(doc.bodies().len(), count, "{op:?}");
        assert_eq!(doc.history_depth(), 1, "{op:?}");
        // Committing makes exactly what was previewed.
        let made = doc.bodies().last().unwrap();
        assert_eq!(made, &shown, "{op:?}");
        let f = facts(&kernel, made);
        assert!((f.volume - volume).abs() < 1e-6, "{op:?}: {}", f.volume);
        assert!((f.lower[2] - low).abs() < 1e-6, "{op:?}: {:?}", f.lower);
        if op == ExtrudeOp::New {
            assert_eq!(doc.bodies()[0], block, "New body leaves the block alone");
        }
        if op == ExtrudeOp::Intersect {
            assert!(f.lower[0] > 4.999 && f.upper[0] < 15.001 && f.upper[2] < 10.001);
            assert_eq!(model.status.as_deref(), Some("Kept where the extrusion overlaps Body 1"));
        }
        // The next extrusion starts back on Auto.
        assert_eq!(model.extrude_op, ExtrudeOp::Auto);
        assert!(doc.undo());
        assert_eq!(doc.bodies(), [block]);
    }
}

#[test]
fn switching_operations_changes_only_the_preview() {
    let kernel = crate::test_engine::kernel();
    let (mut doc, mut model, block) = crossing(20.);
    assert_eq!(model.extrude_op, ExtrudeOp::Auto);
    // Auto off a body's face makes a new body, as before.
    assert_eq!(model.preview(&doc, &kernel).len(), 2);
    model.extrude_op = ExtrudeOp::Intersect;
    let preview = model.preview(&doc, &kernel);
    assert_eq!(preview.len(), 1);
    assert!((facts(&kernel, &preview[0].1).volume - 1000.).abs() < 1e-6);
    model.extrude_op = ExtrudeOp::Cut;
    assert!((facts(&kernel, &model.preview(&doc, &kernel)[0].1).volume - 3000.).abs() < 1e-6);
    assert_eq!(doc.history_depth(), 0);
    assert_eq!(doc.bodies(), std::slice::from_ref(&block));
    model.cancel();
    assert_eq!(model.extrude_op, ExtrudeOp::Auto);
    model.commit(&mut doc, &kernel);
    assert_eq!((doc.history_depth(), doc.bodies()), (0, &[block][..]));
}

#[test]
fn intersect_with_no_overlap_explains_and_keeps_the_model() {
    let kernel = crate::test_engine::kernel();
    // Only touches the block's bottom face.
    let (mut doc, mut model, block) = crossing(10.);
    model.extrude_op = ExtrudeOp::Intersect;
    model.extrude_target = doc.id_at(0);
    model.commit(&mut doc, &kernel);
    assert!(model.error.as_deref().unwrap().contains("don't overlap"), "{:?}", model.error);
    assert_eq!((doc.history_depth(), doc.bodies()), (0, &[block.clone()][..]));
    // Still extruding, so the operation can be changed and tried again.
    assert!(matches!(model.tool, Tool::SketchExtrude { .. }));
    assert_eq!(model.extrude_op, ExtrudeOp::Intersect);
    model.extrude_op = ExtrudeOp::New;
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    assert_eq!((doc.history_depth(), doc.bodies().len()), (1, 2));

    // Far away and no body picked: nothing to work on.
    let (mut doc, mut model, block) = crossing(20.);
    model.extrude = Some((square(100., 100., 110., 110., -10.), None));
    for op in [ExtrudeOp::Join, ExtrudeOp::Cut, ExtrudeOp::Intersect] {
        model.extrude_op = op;
        assert_eq!(model.preview(&doc, &kernel).len(), 1);
        model.commit(&mut doc, &kernel);
        assert!(model.error.as_deref().unwrap().contains("doesn't reach a body"), "{:?}", model.error);
        assert_eq!((doc.history_depth(), doc.bodies()), (0, &[block.clone()][..]));
    }

    // An empty scene: New still works, Intersect explains.
    let mut doc = Document::default();
    let (_, mut model, _) = crossing(20.);
    model.extrude_op = ExtrudeOp::Intersect;
    model.commit(&mut doc, &kernel);
    assert!(model.error.as_deref().unwrap().contains("doesn't reach a body"));
    assert_eq!(doc.history_depth(), 0);
    model.extrude_op = ExtrudeOp::New;
    model.commit(&mut doc, &kernel);
    assert_eq!((model.error.as_deref(), doc.bodies().len()), (None, 1));
}

#[test]
fn extrude_operations_handle_odd_distances_and_shapes() {
    let kernel = crate::test_engine::kernel();
    // Zero and non-finite distances make no edit.
    for distance in [0., f64::NAN, f64::INFINITY] {
        let (mut doc, mut model, block) = crossing(distance);
        model.extrude_op = ExtrudeOp::Intersect;
        model.commit(&mut doc, &kernel);
        assert_eq!((doc.history_depth(), doc.bodies()), (0, &[block][..]), "{distance}");
    }
    // Downwards from above, a very long sweep, and one wholly inside.
    let above = (square(5., 5., 15., 15., 20.), -15., 500.);
    let long = (square(5., 5., 15., 15., -10.), 1000., 1000.);
    let inside = (square(5., 5., 15., 15., 2.), 5., 500.);
    for (profile, distance, volume) in [above, long, inside] {
        let (mut doc, mut model, _) = crossing(distance);
        model.extrude = Some((profile, None));
        model.extrude_op = ExtrudeOp::Intersect;
        model.commit(&mut doc, &kernel);
        assert_eq!(model.error, None, "{distance}");
        assert!((facts(&kernel, &doc.bodies()[0]).volume - volume).abs() < 1e-6, "{distance}");
    }
    // A hole in the profile stays open in the overlap and in a new body.
    for (op, volume) in [(ExtrudeOp::Intersect, 960.), (ExtrudeOp::New, 1920.)] {
        let (mut doc, mut model, _) = crossing(20.);
        model.extrude_holes = vec![square(9., 9., 11., 11., -10.)];
        model.extrude_op = op;
        model.commit(&mut doc, &kernel);
        assert_eq!(model.error, None, "{op:?}");
        let made = doc.bodies().last().unwrap();
        assert!((facts(&kernel, made).volume - volume).abs() < 1e-6, "{op:?}");
    }
    // Overlapping a U in two places would leave two pieces: refused.
    let u = Body::extrude_rectangle([0.; 3], 30., 20., 10.)
        .unwrap()
        .with_feature(Feature::Boolean {
            op: BooleanOp::Subtract,
            body: Box::new(Body::extrude_rectangle([10., -1., -1.], 10., 22., 12.).unwrap()),
        })
        .unwrap();
    let (_, mut model, _) = crossing(20.);
    let mut doc = Document::from_bodies(vec![u.clone()]);
    model.extrude = Some((square(5., 5., 25., 15., -10.), None));
    model.extrude_op = ExtrudeOp::Intersect;
    model.commit(&mut doc, &kernel);
    assert!(model.error.as_deref().unwrap().contains("separate pieces"), "{:?}", model.error);
    assert_eq!((doc.history_depth(), doc.bodies()), (0, &[u][..]));
}

#[test]
fn extrude_operation_uses_the_picked_body_only() {
    let kernel = crate::test_engine::kernel();
    let a = Body::extrude_rectangle([0.; 3], 20., 20., 10.).unwrap();
    let b = Body::extrude_rectangle([30., 0., 0.], 20., 20., 10.).unwrap();
    let mut doc = Document::from_bodies(vec![a.clone(), b]);
    let (first, second) = (doc.id_at(0).unwrap(), doc.id_at(1).unwrap());
    // Same name on both, with punctuation and non-ASCII.
    for id in [first, second] {
        let mut info = doc.body_info(id);
        info.name = "Bracket ✓ (v2)".into();
        doc.set_body_info(id, info);
    }
    let mut model = Modeling {
        extrude: Some((square(15., 5., 35., 15., -10.), None)),
        tool: Tool::SketchExtrude { anchor: [0.; 2], per_mm: [0., 0.01], distance: 20. },
        extrude_op: ExtrudeOp::Intersect,
        ..Modeling::default()
    };
    // Crosses both; the first is used unless another is picked.
    assert_eq!(model.extrude_target(&doc), Some(first));
    model.extrude_target = Some(second);
    assert_eq!(model.extrude_target(&doc), Some(second));
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    assert_eq!(doc.bodies()[0], a, "the other body is untouched");
    let f = facts(&kernel, &doc.bodies()[1]);
    assert!((f.volume - 500.).abs() < 1e-6 && f.lower[0] > 29.999, "{f:?}");
    assert_eq!(model.status.as_deref(), Some("Kept where the extrusion overlaps Bracket ✓ (v2)"));
    // A second confirm adds nothing.
    model.commit(&mut doc, &kernel);
    assert_eq!(doc.history_depth(), 1);
}

#[test]
fn ground_rectangle_and_face_rectangle_take_the_operation() {
    let kernel = crate::test_engine::kernel();
    // Ground rectangle up 20 mm through a block sitting 5 mm below the ground.
    let block = Body::extrude_rectangle([0., 0., -5.], 20., 20., 10.).unwrap();
    let profile = Rectangle { base: [5., 5., 0.], width: 10., depth: 10. };
    for (op, count, volume) in [
        (ExtrudeOp::Auto, 2, 2000.),
        (ExtrudeOp::New, 2, 2000.),
        (ExtrudeOp::Join, 1, 5500.),
        (ExtrudeOp::Intersect, 1, 500.),
    ] {
        let mut doc = Document::from_bodies(vec![block.clone()]);
        let mut model = Modeling {
            tool: Tool::Extrude { profile, anchor: 0., height: 20. },
            extrude_op: op,
            ..Modeling::default()
        };
        model.commit(&mut doc, &kernel);
        assert_eq!(model.error, None, "{op:?}");
        assert_eq!((doc.bodies().len(), doc.history_depth()), (count, 1), "{op:?}");
        let f = facts(&kernel, doc.bodies().last().unwrap());
        assert!((f.volume - volume).abs() < 1e-6, "{op:?} {}", f.volume);
    }
    // A rectangle drawn on a face: Auto makes a new body; Cut uses that face's body.
    let camera = Camera::default();
    for (op, count, volume) in [(ExtrudeOp::Auto, 2, 300.), (ExtrudeOp::Cut, 1, 4000. - 300.)] {
        let mut doc = Document::from_bodies(vec![Body::extrude_rectangle([0.; 3], 20., 20., 10.).unwrap()]);
        let view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.rectangle();
        for p in [[5., 5., 10.], [15., 15., 10.]] {
            model.motion(cursor(view, p), view);
            model.press(cursor(view, p), view, &shown, &mut doc, &kernel);
        }
        let Tool::SketchExtrude { distance, .. } = &mut model.tool else {
            panic!("not extruding: {:?}", model.error)
        };
        *distance = if op == ExtrudeOp::Cut { -3. } else { 3. };
        model.extrude_op = op;
        model.commit(&mut doc, &kernel);
        assert_eq!(model.error, None, "{op:?}");
        assert_eq!(doc.bodies().len(), count, "{op:?}");
        let f = facts(&kernel, doc.bodies().last().unwrap());
        assert!((f.volume - volume).abs() < 1e-6, "{op:?} {}", f.volume);
    }
}

#[test]
fn extrude_operation_undoes_redoes_and_saves() {
    let kernel = crate::test_engine::kernel();
    let (mut doc, mut model, block) = crossing(20.);
    model.extrude_op = ExtrudeOp::Intersect;
    model.commit(&mut doc, &kernel);
    let overlap = doc.bodies()[0].clone();
    let id = doc.id_at(0);
    assert_eq!(doc.history_depth(), 1);
    assert!(doc.undo());
    assert_eq!(doc.bodies(), [block]);
    assert!(doc.redo());
    assert_eq!((doc.bodies(), doc.id_at(0)), (&[overlap.clone()][..], id));
    let mut bytes = Vec::new();
    cad_io::encode(&doc, &mut bytes).unwrap();
    let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(reopened.bodies(), doc.bodies());
    let (a, b) = (facts(&kernel, &reopened.bodies()[0]), facts(&kernel, &overlap));
    assert!((a.volume - b.volume).abs() < 1e-9);
}

#[test]
fn move_drag_reuses_committed_mesh_until_commit_under_both_engines() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = crate::engine_setting::make_kernel(engine);
        let mut doc = Document::from_bodies(vec![
            Body::new([0.; 3], [20., 14., 8.]).unwrap(),
            Body::new([24., 0., 0.], [4., 6., 3.]).unwrap(),
        ]);
        let moving = doc.id_at(0).unwrap();
        let stationary = doc.id_at(1).unwrap();
        let mut model = Modeling::default();
        model.tool = Tool::Move { id: moving, offset: [0.; 3] };
        model.grip_drag = Some(GripDrag::Arrow {
            axis: 0,
            anchor: [0.; 2],
            per_mm: [0.125, 0.],
            start: 0.,
        });
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let original = kernel.evaluate(&doc.bodies()[0]);
        let cached = kernel.cached_shapes();
        for x in [1., 2., 4.] {
            assert!(model.drag_grip([x as f32 * 0.125, 0.], view));
            let (shown, translation) = model.viewport_preview(&doc, &kernel, true);
            assert_eq!(translation, Some((moving, [x, 0., 0.])));
            assert_eq!(shown[0].1, doc.bodies()[0]);
            assert!(std::rc::Rc::ptr_eq(&original, &kernel.evaluate(&shown[0].1)));
            assert_eq!(kernel.cached_shapes(), cached);
            assert_eq!(doc.history_depth(), 0);
            let preview = Modeling::move_mesh_view(moving, view, translation);
            assert_eq!(cursor(preview, [0.; 3]), cursor(view, [x, 0., 0.]));
            let unchanged = Modeling::move_mesh_view(stationary, view, translation);
            assert_eq!(cursor(unchanged, [0.; 3]), cursor(view, [0.; 3]));
        }
        let (exact, translation) = model.viewport_preview(&doc, &kernel, false);
        assert!(translation.is_none());
        assert_eq!(exact[0].1.origin(), [4., 0., 0.]);
        model.cancel();
        assert!(model.viewport_preview(&doc, &kernel, true).1.is_none());
        assert_eq!(doc.bodies()[0].origin(), [0.; 3]);
        assert_eq!(doc.history_depth(), 0);

        model.tool = Tool::Move { id: moving, offset: [4., 0., 0.] };
        model.commit(&mut doc, &kernel);
        assert_eq!(doc.bodies()[0].origin(), [4., 0., 0.]);
        assert_eq!(doc.history_depth(), 1);
        assert!(doc.undo());
        assert_eq!(doc.bodies()[0].origin(), [0.; 3]);
    }
}

#[test]
fn exact_move_preview_places_the_validated_brep_and_reuses_source_mesh_identity() {
    let source = Body::new([0.; 3], [30., 20., 8.]).unwrap().drawn()
        .with_feature(Feature::Hole { centre: [10., 10., 8.], direction: [0., 0., -1.], diameter: 4. }).unwrap()
        .with_feature(Feature::Hole { centre: [20., 10., 8.], direction: [0., 0., -1.], diameter: 5. }).unwrap();
    let mesh = Body::imported_mesh(vec![[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]]).unwrap();
    let stationary = Body::new([60., 20., 10.], [5.; 3]).unwrap();
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let mut doc = Document::from_bodies(vec![source.clone(), stationary.clone(), mesh.clone()]);
        let id = doc.id_at(0).unwrap();
        let offset = [2.25, -3.5, 1.75];
        let original = kernel.evaluate(&source);
        let original_shape = original.as_ref().as_ref().unwrap();
        assert!(original_shape.facts.valid);
        let mut model = Modeling::default();
        model.tool = Tool::Move { id, offset };
        let (shown, translation) = model.viewport_preview(&doc, &kernel, false);
        assert!(translation.is_none());
        let recipe = source.moved(&Motion::translation(offset)).unwrap();
        assert_eq!(shown[0].1, recipe);
        assert_eq!(shown[1].1, stationary);
        assert_eq!(doc.history_depth(), 0);
        assert_eq!(doc.bodies()[0], source);
        let cached = kernel.evaluate(&shown[0].1);
        let shape = cached.as_ref().as_ref().unwrap();
        assert!(shape.facts.valid);
        let actual = shape.solid().unwrap().facts().unwrap();
        let cold_kernel = Kernel::with_engine(engine);
        let cold = cold_kernel.evaluate(&recipe);
        let independently_built = cold.as_ref().as_ref().unwrap();
        assert!(independently_built.facts.valid);
        assert!((actual.volume - independently_built.facts.volume).abs() < 1e-6);
        assert_eq!(actual.faces, independently_built.facts.faces);
        assert_eq!(actual.solids, independently_built.facts.solids);
        for i in 0..3 {
            assert!((actual.lower[i] - independently_built.facts.lower[i]).abs() < 1e-6);
            assert!((actual.upper[i] - independently_built.facts.upper[i]).abs() < 1e-6);
        }
        // A rebuilt equivalent need not keep vertex ordering; the rigid placed
        // mesh must preserve the exact source topology and face indices.
        assert_eq!(shape.mesh.mesh.triangles, original_shape.mesh.mesh.triangles);
        assert_eq!(shape.mesh.mesh.faces, original_shape.mesh.mesh.faces);
        assert_eq!(shape.mesh.mesh.vertices.len(), original_shape.mesh.mesh.vertices.len());
        for (a, b) in original_shape.mesh.mesh.vertices.iter().zip(&shape.mesh.mesh.vertices) {
            assert_eq!(*b, std::array::from_fn(|i| a[i] + offset[i]));
        }
        assert!(std::rc::Rc::ptr_eq(&cached, &kernel.evaluate(&recipe)));
        model.commit(&mut doc, &kernel);
        assert_eq!(doc.bodies()[0], recipe);
        assert_eq!(doc.history_depth(), 1);
        assert!(doc.undo());
        assert_eq!(doc.bodies()[0], source);
        assert!(doc.redo());
        assert_eq!(doc.bodies()[0], recipe);
        assert!(doc.undo());
        // Same ID and offset, but a changed source recipe must not use the old
        // cached moved geometry or its volume.
        let changed = source.clone().with_feature(Feature::Hole {
            centre: [6., 5., 8.], direction: [0., 0., -1.], diameter: 2.,
        }).unwrap();
        doc.modify(id, changed.clone()).unwrap();
        let depth = doc.history_depth();
        model.tool = Tool::Move { id, offset };
        let (shown, _) = model.viewport_preview(&doc, &kernel, false);
        assert_eq!(shown[0].1, changed.moved(&Motion::translation(offset)).unwrap());
        let changed_result = kernel.evaluate(&shown[0].1);
        assert!(!std::rc::Rc::ptr_eq(&cached, &changed_result));
        assert!(changed_result.as_ref().as_ref().unwrap().facts.volume < shape.facts.volume);
        assert_eq!(doc.history_depth(), depth);
        // Mesh-only input still follows the existing move path, not B-rep placement.
        let mesh_id = doc.id_at(2).unwrap();
        model.tool = Tool::Move { id: mesh_id, offset };
        let (shown, translation) = model.viewport_preview(&doc, &kernel, false);
        assert!(translation.is_none());
        assert_eq!(shown[2].1, mesh.moved(&Motion::translation(offset)).unwrap());
        assert!(kernel.evaluate(&shown[2].1).as_ref().as_ref().unwrap().solid().is_err());
        assert_eq!(doc.history_depth(), depth);
    }
}

fn move_fixture_with_holes() -> Body {
    let mut body = Body::new([0.; 3], [100., 80., 8.]).unwrap().drawn();
    for i in 0..5 {
        for j in 0..4 {
            body = body.with_feature(Feature::Hole {
                centre: [10. + i as f64 * 20., 10. + j as f64 * 20., 8.],
                direction: [0., 0., -1.], diameter: 4.,
            }).unwrap();
        }
    }
    body
}

#[test]
#[ignore = "manual timing of exact move preview; CPU geometry only, not GUI frames"]
fn benchmark_exact_move_preview_with_twenty_holes() {
    let body = move_fixture_with_holes();
    let doc = Document::from_bodies(vec![body.clone(), Body::new([120., 0., 0.], [20.; 3]).unwrap()]);
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let evaluated = kernel.evaluate(&body);
        let source = evaluated.as_ref().as_ref().unwrap();
        assert!(source.facts.valid);
        let n = source.mesh.mesh.triangles.len();
        let mut samples = Vec::new();
        let mut model = Modeling::default();
        for x in [1.5, 2.5, 3.5, 4.5, 5.5] {
            model.tool = Tool::Move { id: doc.id_at(0).unwrap(), offset: [x, 0., 0.] };
            let start = std::time::Instant::now();
            let (shown, translation) = model.viewport_preview(&doc, &kernel, false);
            samples.push(start.elapsed().as_secs_f64() * 1000.);
            assert!(translation.is_none());
            assert_eq!(shown[0].1, body.moved(&Motion::translation([x, 0., 0.])).unwrap());
            let moved = kernel.evaluate(&shown[0].1);
            let facts = &moved.as_ref().as_ref().unwrap().facts;
            assert!(facts.valid && (facts.volume - source.facts.volume).abs() < 1e-5);
            assert!((facts.lower[0] - source.facts.lower[0] - x).abs() < 1e-6);
        }
        samples.sort_by(f64::total_cmp);
        println!("{engine:?}: {n} triangles, exact preview times ms {samples:?}; median {:.4} ms", samples[samples.len()/2]);
        assert_eq!(doc.history_depth(), 0);
    }
}

#[test]
fn pattern_defaults_use_actual_extended_bounds_for_both_pitches_and_mirror_plane() {
    let points = [[40.,0.,0.], [40.,80.,0.], [40.,80.,20.], [40.,0.,20.]];
    let source = Body::new([0.; 3], [40.,80.,20.]).unwrap().drawn()
        .with_feature(Feature::Extrude {
            profile: Profile { normal: [1.,0.,0.], curves: (0..4).map(|i| Curve::Line { a: points[i], b: points[(i+1)%4] }).collect() },
            distance: 100.,
        }).unwrap();
    let mut observations = Vec::new();
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let doc = Document::from_bodies(vec![source.clone()]);
        let id = doc.id_at(0).unwrap();
        let evaluated = kernel.evaluate(&source);
        let facts = &evaluated.as_ref().as_ref().unwrap().facts;
        assert!(facts.valid);
        assert!((facts.upper[0] - 140.).abs() < 1e-6);
        assert_eq!(source.bounds().1[0], 40.);
        let mut model = Modeling::default();
        model.pattern(&doc, Some(id), &kernel);
        model.pattern.kind = PatternKind::Row;
        model.pattern.count = 2;
        let row = model.preview(&doc, &kernel);
        assert_eq!(row.len(), 2);
        let a = kernel.evaluate(&row[1].1);
        let row_gap = a.as_ref().as_ref().unwrap().facts.lower[0] - facts.upper[0];

        model.pattern.kind = PatternKind::Grid;
        model.pattern.count = 2;
        model.pattern.count2 = 2;
        let grid = model.preview(&doc, &kernel);
        assert_eq!(grid.len(), 4);
        let b = kernel.evaluate(&grid[1].1);
        let grid_gap = b.as_ref().as_ref().unwrap().facts.lower[1] - facts.upper[1];

        model.pattern.kind = PatternKind::Mirror;
        let mirror = model.preview(&doc, &kernel);
        assert_eq!(mirror.len(), 2);
        let c = kernel.evaluate(&mirror[1].1);
        let mirror_gap = c.as_ref().as_ref().unwrap().facts.lower[0] - facts.upper[0];
        println!("{engine:?}: pitch X {:.3}, Y {:.3}, mirror X {:.3}; actual gaps X {row_gap:.3}, Y {grid_gap:.3}, mirror {mirror_gap:.3}",
            model.pattern.spacing, model.pattern.spacing2, model.pattern.at);
        observations.push((engine, model.pattern.spacing, model.pattern.spacing2, model.pattern.at, row_gap, grid_gap, mirror_gap));
        assert_eq!(doc.bodies(), &[source.clone()]);
        assert_eq!(doc.history_depth(), 0);
    }
    for (engine, dx, dy, plane, row, grid, mirror) in observations {
        assert!((dx - 145.).abs() < 1e-6 && (dy - 85.).abs() < 1e-6
            && (plane - 140.).abs() < 1e-6 && (row - 5.).abs() < 1e-6
            && (grid - 5.).abs() < 1e-6 && mirror.abs() < 1e-6,
            "{engine:?}: defaults must use actual evaluated bounds, not base size");
    }
}

#[test]
fn pattern_axis_controls_use_actual_extents_and_keep_manual_spacing() {
    let points = [[40.,0.,0.], [40.,80.,0.], [40.,80.,20.], [40.,0.,20.]];
    let source = Body::new([0.; 3], [40.,80.,20.]).unwrap().drawn()
        .with_feature(Feature::Extrude {
            profile: Profile { normal: [1.,0.,0.], curves: (0..4).map(|i| Curve::Line { a: points[i], b: points[(i+1)%4] }).collect() },
            distance: 100.,
        }).unwrap();
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let mut doc = Document::from_bodies(vec![source.clone()]);
        let id = doc.id_at(0).unwrap();
        let mut model = Modeling::default();
        model.pattern(&doc, Some(id), &kernel);
        model.pattern.kind = PatternKind::Row;
        model.pattern.count = 2;
        let ctx = egui::Context::default();
        let frame = |model: &mut Modeling, doc: &mut Document, events: Vec<egui::Event>| {
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 800.))),
                events, ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| { model.controls(ui, doc, &kernel); }); })
        };
        fn collect(shape: &egui::Shape, label: &str, positions: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::Text(t) if t.galley.job.text == label => positions.push(t.pos + t.galley.size() / 2.),
                egui::Shape::Vec(shapes) => for shape in shapes { collect(shape, label, positions); },
                _ => {}
            }
        }
        let click = |model: &mut Modeling, doc: &mut Document, label: &str, index: usize| {
            let out = frame(model, doc, vec![]);
            let mut positions = Vec::new();
            for s in &out.shapes { collect(&s.shape, label, &mut positions); }
            positions.sort_by(|a, b| a.y.total_cmp(&b.y));
            let pos = *positions.get(index).unwrap_or_else(|| panic!("Missing control: {label} #{index}"));
            let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(model, doc, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(model, doc, vec![press(false)]);
        };
        model.pattern.spacing = 160.5;
        frame(&mut model, &mut doc, vec![]);
        assert_eq!(model.pattern.spacing, 160.5);
        click(&mut model, &mut doc, "Y", 0);
        assert_eq!(model.pattern.axis, 1);
        assert!((model.pattern.spacing - 85.).abs() < 1e-6);
        assert_eq!(model.pattern.axis2, 2);
        assert!((model.pattern.spacing2 - 25.).abs() < 1e-6);
        click(&mut model, &mut doc, "Grid", 0);
        assert_eq!(model.pattern.kind, PatternKind::Grid);
        click(&mut model, &mut doc, "X", 1);
        assert_eq!(model.pattern.axis2, 0);
        assert!((model.pattern.spacing2 - 145.).abs() < 1e-6);
        model.pattern.spacing2 = 199.25;
        frame(&mut model, &mut doc, vec![]);
        assert_eq!(model.pattern.spacing2, 199.25);
        click(&mut model, &mut doc, "Mirror", 0);
        assert_eq!(model.pattern.kind, PatternKind::Mirror);
        click(&mut model, &mut doc, "X", 0);
        assert!((model.pattern.at - 140.).abs() < 1e-6);
        for (label, at) in [("Low side", 0.), ("Middle", 70.), ("High side", 140.)] {
            click(&mut model, &mut doc, label, 0);
            assert!((model.pattern.at - at).abs() < 1e-6, "{engine:?} {label}");
        }
        assert_eq!(doc.history_depth(), 0);
        assert_eq!(doc.bodies(), &[source.clone()]);
        let shown = model.preview(&doc, &kernel);
        model.commit(&mut doc, &kernel);
        assert_eq!(doc.bodies().len(), 2);
        assert_eq!(doc.bodies()[1], shown[1].1);
        assert_eq!(doc.history_depth(), 1);
        assert!(doc.undo());
        assert_eq!(doc.bodies(), &[source.clone()]);
    }
}

#[test]
fn pattern_refuses_source_hidden_or_locked_after_it_was_picked() {
    let source = Body::extrude_rectangle([0.; 3], 30., 20., 8.).unwrap();
    let mut observations = Vec::new();
    fn has_text(shape: &egui::Shape, text: &str) -> bool {
        match shape {
            egui::Shape::Text(t) => t.galley.job.text == text,
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| has_text(shape, text)),
            _ => false,
        }
    }
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        for join in [false, true] {
            let kernel = Kernel::with_engine(engine);
            let mut doc = Document::from_bodies(vec![source.clone()]);
            let id = doc.id_at(0).unwrap();
            let layer = doc.add_layer("Protected parts");
            let mut info = doc.body_info(id);
            info.layer = layer;
            doc.set_body_info(id, info.clone());
            let mut model = Modeling::default();
            model.pattern(&doc, Some(id), &kernel);
            model.pattern.kind = PatternKind::Row;
            model.pattern.count = 2;
            model.pattern.spacing = 10.;
            model.pattern.join = join;
            if join {
                // Source is locked only after the Pattern picked it.
                doc.layer_mut(layer).unwrap().locked = true;
            } else {
                // A hidden source must not produce a visible duplicate.
                info.visible = false;
                doc.set_body_info(id, info.clone());
            }
            let before = doc.history_depth();
            let preview = model.preview(&doc, &kernel);
            let ctx = egui::Context::default();
            let output = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 800.))),
                ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| { model.controls(ui, &mut doc, &kernel); }); });
            assert!(output.shapes.iter().all(|s| !has_text(&s.shape, "Apply") && !has_text(&s.shape, "Make 1 copy")));
            model.commit(&mut doc, &kernel);
            let actual = kernel.evaluate(&doc.bodies()[0]);
            let volume = actual.as_ref().as_ref().unwrap().facts.volume;
            println!("{engine:?} join={join}: preview bodies {}, final bodies {}, source volume {volume:.3}, history {}→{}, error {:?}",
                preview.len(), doc.bodies().len(), before, doc.history_depth(), model.error);
            let unchanged = doc.bodies() == &[source.clone()] && doc.history_depth() == before;
            let preview_unchanged = preview.len() == 1 && preview[0].1 == source;
            observations.push((engine, join, unchanged, preview_unchanged, model.error.clone()));
            // Restoring access resumes the same pending transform without
            // editing any other source or resetting the chosen pitch.
            if join {
                doc.layer_mut(layer).unwrap().locked = false;
            } else {
                info.visible = true;
                doc.set_body_info(id, info);
            }
            assert_eq!(model.pattern.spacing, 10.);
            assert_eq!(model.pattern.join, join);
            let restored = model.preview(&doc, &kernel);
            if join {
                let combined = kernel.evaluate(&restored[0].1);
                assert!((combined.as_ref().as_ref().unwrap().facts.volume - 6400.).abs() < 1e-6);
            } else {
                assert_eq!(restored.len(), 2);
                assert_eq!(restored[1].1, source.moved(&Motion::translation([10.,0.,0.])).unwrap());
            }
            assert_eq!(doc.history_depth(), before);
            model.commit(&mut doc, &kernel);
            assert!(model.error.is_none());
            assert_eq!(doc.history_depth(), before + 1);
        }
    }
    for (engine, join, unchanged, preview_unchanged, error) in observations {
        assert!(unchanged && preview_unchanged && error.as_deref().is_some_and(|e| e.contains("visible, unlocked")),
            "{engine:?} join={join}: protected source was not refused");
    }
}

#[test]
fn pattern_refuses_deleted_source_and_resumes_restored_selection() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        for join in [false, true] {
            let kernel = Kernel::with_engine(engine);
            let source = Body::extrude_rectangle([0.; 3], 30., 20., 8.).unwrap();
            let mut doc = Document::from_bodies(vec![source.clone()]);
            let id = doc.id_at(0).unwrap();
            let mut model = Modeling::default();
            model.pattern(&doc, Some(id), &kernel);
            model.pattern.kind = PatternKind::Row;
            model.pattern.count = 2;
            model.pattern.spacing = 10.;
            model.pattern.join = join;
            assert!(doc.delete(id));
            let before = doc.history_depth();
            assert!(model.preview(&doc, &kernel).is_empty());
            model.commit(&mut doc, &kernel);
            assert!(model.error.as_deref().unwrap().contains("no longer in the scene"));
            assert!(doc.bodies().is_empty());
            assert_eq!(doc.history_depth(), before);
            assert!(doc.undo());
            assert_eq!(doc.bodies(), &[source]);
            assert_eq!(model.pattern.spacing, 10.);
            let shown = model.preview(&doc, &kernel);
            assert_eq!(shown.len(), if join {1} else {2});
            model.commit(&mut doc, &kernel);
            assert!(model.error.is_none(), "{:?}", model.error);
            assert_eq!(doc.history_depth(), before);
        }
    }
}

#[test]
fn pattern_copies_preserve_source_names_layers_history_and_independent_visibility() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let source = Body::extrude_rectangle([0.; 3], 30., 20., 8.).unwrap();
        let mut doc = Document::from_bodies(vec![source.clone(), Body::new([100., 100., 0.], [5.; 3]).unwrap()]);
        let ids: Vec<_> = doc.ids().collect();
        let layer = doc.add_layer("Magnet hardware");
        let mut info = doc.body_info(ids[0]);
        info.name = "Magnet socket".into();
        info.layer = layer;
        doc.set_body_info(ids[0], info.clone());
        let mut existing = doc.body_info(ids[1]);
        existing.name = "Magnet socket copy 1".into();
        doc.set_body_info(ids[1], existing.clone());
        let mut model = Modeling::default();
        model.pattern(&doc, Some(ids[0]), &kernel);
        model.pattern.kind = PatternKind::Row;
        model.pattern.count = 3;
        model.pattern.spacing = 40.;
        let history = doc.history_depth();
        let before = doc.bodies().to_vec();
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
        let all: Vec<_> = doc.ids().collect();
        let copies = &all[2..];
        assert_eq!(copies.len(), 2);
        let copy_info: Vec<_> = copies.iter().map(|&id| doc.body_info(id)).collect();
        println!("{engine:?}: pattern copy metadata {copy_info:?}");
        assert_eq!(copy_info.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Magnet socket copy 2", "Magnet socket copy 3"]);
        assert!(copy_info.iter().all(|i| i.layer == layer && i.visible));
        assert_eq!(doc.body_info(ids[0]), info);
        assert_eq!(doc.body_info(ids[1]), existing);
        assert_eq!(&doc.bodies()[..2], before);
        assert_eq!(doc.history_depth(), history + 1);
        let after = doc.bodies().to_vec();
        assert!(doc.undo());
        assert_eq!(doc.bodies(), before);
        assert!(doc.redo());
        assert_eq!(doc.bodies(), after);
        for (&copy, expected) in copies.iter().zip(&copy_info) {
            assert_eq!(&doc.body_info(copy), expected);
        }
        let mut hidden = doc.body_info(copies[0]);
        hidden.visible = false;
        doc.set_body_info(copies[0], hidden);
        assert!(!doc.is_body_shown(copies[0]));
        assert!(doc.is_body_shown(copies[1]));
        assert!(doc.is_body_shown(ids[0]));
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        let reopened_ids: Vec<_> = reopened.ids().collect();
        assert_eq!(reopened.bodies(), doc.bodies());
        for (&original, reopened_id) in all.iter().zip(reopened_ids) {
            assert_eq!(reopened.body_info(reopened_id), doc.body_info(original));
        }
        assert_eq!(reopened.layers()[layer].name, "Magnet hardware");
    }
}

#[test]
fn pattern_copies_of_board_pieces_are_named_plain_parts_not_live_board_members() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let mut doc = Document::default();
        let mut pcb = cad_pcb::Pcb::rectangle(40., 30.);
        pcb.footprints.push(cad_pcb::library::part("R_0805", "R1", [10.,10.], 0.).unwrap());
        crate::board::import(&mut doc, &kernel, &cad_pcb::kicad::write(&pcb), "test").unwrap();
        let pieces = crate::board::pieces(&doc);
        assert_eq!(pieces.len(), 2);
        let id = pieces[1].0;
        let info = doc.body_info(id);
        assert!(crate::board::is_board_piece(&doc, id));
        let mut model = Modeling::default();
        model.pattern(&doc, Some(id), &kernel);
        model.pattern.kind = PatternKind::Row;
        model.pattern.count = 2;
        model.pattern.spacing = 20.;
        let before = doc.history_depth();
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert_eq!(doc.bodies().len(), 3);
        let copy = doc.id_at(2).unwrap();
        let copied = doc.body_info(copy);
        println!("{engine:?}: board piece {} → {}", info.name, copied.name);
        assert_eq!(copied.name, format!("{} copy 1", info.name));
        assert_eq!(copied.layer, cad_model::PARTS_LAYER);
        assert!(!crate::board::is_board_piece(&doc, copy));
        assert_eq!(crate::board::pieces(&doc), pieces);
        assert_eq!(doc.body_info(id), info);
        assert_eq!(doc.history_depth(), before + 1);
    }
}

#[test]
fn gridhaus_seam_certified_separate_patterns_keep_rigid_cached_geometry() {
    let body=crate::gridhaus::template().bodies()[0].clone();
    let mut failures=Vec::new();
    for engine in [cad_plop::Engine::Occt,cad_plop::Engine::Plop] {
        for kind in [PatternKind::Row,PatternKind::Grid] {
            let kernel=Kernel::with_engine(engine);
            let mut doc=Document::from_bodies(vec![body.clone()]);
            let id=doc.id_at(0).unwrap(); let mut info=doc.body_info(id); info.name="GRIDHAUS carcass".into(); doc.set_body_info(id,info.clone());
            let original=kernel.evaluate(&body); let original=original.as_ref().as_ref().unwrap();
            assert!(original.facts.valid && !original.mesh.manifold && original.mesh.checked_print_triangles().is_some());
            let mut model=Modeling::default(); model.pattern(&doc,Some(id),&kernel);
            model.pattern.kind=kind; model.pattern.count=if kind==PatternKind::Row {4} else {2}; model.pattern.count2=2;
            model.pattern.spacing=125.; model.pattern.spacing2=205.;
            let before=kernel.booleans(); let start=std::time::Instant::now();
            let preview=model.preview(&doc,&kernel); assert_eq!(preview.len(),4);
            for (_,copy) in &preview { assert!(kernel.evaluate(copy).as_ref().as_ref().unwrap().mesh.checked_print_triangles().is_some()); }
            let time=start.elapsed().as_secs_f64()*1000.; let cuts=kernel.booleans()-before;
            eprintln!("{engine:?} {kind:?}: actual GRIDHAUS {} triangles, three cold copies {time:.3}ms and {cuts} Boolean operations",original.mesh.mesh.triangles.len());
            if cuts !=0 { failures.push(format!("{engine:?} {kind:?}: {cuts} repeated Boolean operations")); }
            let seam=original.mesh.checked_print_triangles().unwrap();
            let shifts=if kind==PatternKind::Row {vec![[125.,0.,0.],[250.,0.,0.],[375.,0.,0.]]} else {vec![[0.,205.,0.],[125.,0.,0.],[125.,205.,0.]]};
            for ((_,copy),shift) in preview.iter().skip(1).zip(shifts) {
                let result=kernel.evaluate(copy); let result=result.as_ref().as_ref().unwrap();
                assert!(result.facts.valid && !result.mesh.manifold);
                assert_eq!((result.mesh.unmatched_edges,result.mesh.overused_edges,result.mesh.collapsed_edges),(original.mesh.unmatched_edges,original.mesh.overused_edges,original.mesh.collapsed_edges));
                assert!((result.facts.volume-original.facts.volume).abs()<1e-5);
                for i in 0..3 { assert!((result.facts.lower[i]-original.facts.lower[i]-shift[i]).abs()<1e-6); assert!((result.facts.upper[i]-original.facts.upper[i]-shift[i]).abs()<1e-6); }
                if cuts==0 { assert_eq!(result.mesh.checked_print_triangles().unwrap().as_ptr(),seam.as_ptr()); }
                let part=Document::from_bodies(vec![copy.clone()]);
                assert!(cad_io::prepare_stl(&part,&kernel).is_ok() && cad_io::write_3mf(&part,&kernel).is_ok());
            }
            let history=doc.history_depth(); model.commit(&mut doc,&kernel);
            assert!(model.error.is_none(), "{engine:?} {kind:?}: {:?}",model.error);
            assert_eq!(doc.history_depth(),history+1); assert_eq!(doc.bodies().len(),4);
            assert_eq!(doc.body_info(id),info);
            assert!(doc.ids().skip(1).all(|id|doc.body_info(id).name.contains("copy")));
            assert!(cad_io::prepare_stl(&doc,&kernel).is_ok() && cad_io::write_3mf(&doc,&kernel).is_ok());
            assert!(doc.undo()); assert_eq!(doc.bodies(),&[body.clone()]);
        }
    }
    assert!(failures.is_empty(),"{failures:?}");
}

#[test]
#[ignore = "actual CPU benchmark: cold copies with warm GRIDHAUS source"]
fn benchmark_gridhaus_seam_safe_pattern_copies() {
    let body=crate::gridhaus::template().bodies()[0].clone();
    let doc=Document::from_bodies(vec![body.clone()]);
    for engine in [cad_plop::Engine::Occt,cad_plop::Engine::Plop] {
        for kind in [PatternKind::Row,PatternKind::Grid] {
            let mut times=Vec::new();
            for _ in 0..3 {
                let kernel=Kernel::with_engine(engine); let source=kernel.evaluate(&body); let source=source.as_ref().as_ref().unwrap();
                assert!(!source.mesh.manifold && source.mesh.checked_print_triangles().is_some());
                let mut model=Modeling::default(); model.pattern(&doc,doc.id_at(0),&kernel); model.pattern.kind=kind;
                model.pattern.count=if kind==PatternKind::Row {4} else {2}; model.pattern.count2=2; model.pattern.spacing=125.; model.pattern.spacing2=205.;
                let start=std::time::Instant::now(); let preview=model.preview(&doc,&kernel); assert_eq!(preview.len(),4);
                for (_,body) in &preview { assert!(kernel.evaluate(body).as_ref().as_ref().unwrap().facts.valid); }
                times.push(start.elapsed().as_secs_f64()*1000.);
            }
            times.sort_by(f64::total_cmp); println!("{engine:?} {kind:?} real GRIDHAUS three cold copies CPU median {:.3}ms",times[1]);
        }
    }
}

#[test]
fn separate_row_and_grid_pattern_reuse_checked_rigid_geometry_and_export() {
    let source = Body::new([0.; 3], [30., 20., 8.]).unwrap().drawn()
        .with_feature(Feature::Hole { centre: [10., 10., 8.], direction: [0., 0., -1.], diameter: 4. }).unwrap()
        .with_feature(Feature::Hole { centre: [20., 10., 8.], direction: [0., 0., -1.], diameter: 5. }).unwrap();
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        for (kind, shifts) in [
            (PatternKind::Row, vec![[40.,0.,0.], [80.,0.,0.], [120.,0.,0.]]),
            (PatternKind::Grid, vec![[0.,30.,0.], [0.,60.,0.], [40.,0.,0.], [40.,30.,0.], [40.,60.,0.]]),
        ] {
            let kernel = Kernel::with_engine(engine);
            let cold_kernel = Kernel::with_engine(engine);
            let mut doc = Document::from_bodies(vec![source.clone()]);
            let id = doc.id_at(0).unwrap();
            let evaluated = kernel.evaluate(&source);
            let original = evaluated.as_ref().as_ref().unwrap();
            let mut model = Modeling::default();
            model.pattern(&doc, Some(id), &kernel);
            model.pattern.kind = kind;
            model.pattern.count = if kind == PatternKind::Row {4} else {2};
            model.pattern.count2 = 3;
            model.pattern.spacing = 40.;
            model.pattern.spacing2 = 30.;
            let cuts = kernel.booleans();
            let shown = model.preview(&doc, &kernel);
            assert_eq!(shown.len(), shifts.len() + 1);
            assert_eq!(shown[0], (id, source.clone()));
            assert_eq!(kernel.booleans(), cuts, "rigid copies must not rebuild source holes");
            for ((_, body), shift) in shown.iter().skip(1).zip(shifts) {
                let recipe = source.moved(&Motion::translation(shift)).unwrap();
                assert_eq!(*body, recipe);
                let placed = kernel.evaluate(body);
                let placed = placed.as_ref().as_ref().unwrap();
                let cold = cold_kernel.evaluate(&recipe);
                let cold = cold.as_ref().as_ref().unwrap();
                let actual = placed.solid().unwrap().facts().unwrap();
                assert!(actual.valid && cold.facts.valid && placed.mesh.manifold);
                assert_eq!(actual.solids, cold.facts.solids);
                assert_eq!(actual.faces, cold.facts.faces);
                assert!((actual.volume - cold.facts.volume).abs() < 1e-6);
                for i in 0..3 {
                    assert!((actual.lower[i] - cold.facts.lower[i]).abs() < 1e-6);
                    assert!((actual.upper[i] - cold.facts.upper[i]).abs() < 1e-6);
                }
                assert_eq!(placed.mesh.mesh.triangles, original.mesh.mesh.triangles);
                assert_eq!(placed.mesh.mesh.triangle_faces, original.mesh.mesh.triangle_faces);
                assert_eq!(placed.mesh.mesh.faces, original.mesh.mesh.faces);
                assert_eq!(placed.mesh.mesh.vertices.len(), original.mesh.mesh.vertices.len());
                for (a, b) in original.mesh.mesh.vertices.iter().zip(&placed.mesh.mesh.vertices) {
                    assert_eq!(*b, std::array::from_fn(|i| a[i] + shift[i]));
                }
            }
            assert_eq!(doc.history_depth(), 0);
            model.commit(&mut doc, &kernel);
            assert!(model.error.is_none(), "{engine:?} {kind:?} {:?}", model.error);
            let expected: Vec<_> = shown.iter().map(|(_, b)| b.clone()).collect();
            assert_eq!(doc.bodies(), expected);
            assert_eq!(doc.history_depth(), 1);
            assert_eq!(kernel.booleans(), cuts);
            let mut bytes = Vec::new();
            let mut independently_built = Vec::new();
            cad_io::write_stl(&doc, &kernel, &mut bytes).unwrap();
            cad_io::write_stl(&doc, &cold_kernel, &mut independently_built).unwrap();
            let placed_stl = cad_io::check_stl(&cad_io::read_stl(&bytes).unwrap());
            let cold_stl = cad_io::check_stl(&cad_io::read_stl(&independently_built).unwrap());
            assert!(placed_stl.closed && placed_stl.oriented && placed_stl.shell_issue.is_none());
            assert!(cold_stl.closed && cold_stl.oriented && cold_stl.shell_issue.is_none());
            assert_eq!(placed_stl.triangles, cold_stl.triangles);
            for i in 0..3 {
                assert!((placed_stl.low[i] - cold_stl.low[i]).abs() < 1e-5);
                assert!((placed_stl.high[i] - cold_stl.high[i]).abs() < 1e-5);
            }
            assert!((placed_stl.volume - cold_stl.volume).abs() < 0.01);
            assert!(doc.undo());
            assert_eq!(doc.bodies(), &[source.clone()]);
            assert!(doc.redo());
            assert_eq!(doc.bodies(), expected);
        }
    }
}

#[test]
fn separate_pattern_preserves_invalid_source_refusal_and_mesh_copy_path() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let invalid = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap().drawn()
            .with_feature(Feature::Boolean {
                op: BooleanOp::Union,
                body: Box::new(Body::extrude_rectangle([60.,0.,0.], 5.,5.,5.).unwrap()),
            }).unwrap();
        assert!(kernel.evaluate(&invalid).as_ref().is_err());
        let mut doc = Document::from_bodies(vec![invalid.clone()]);
        let mut model = Modeling::default();
        model.pattern(&doc, doc.id_at(0), &kernel);
        model.pattern.kind = PatternKind::Row;
        model.pattern.count = 2;
        model.pattern.spacing = 30.;
        assert_eq!(model.preview(&doc, &kernel).len(), 1);
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_some());
        assert_eq!(doc.bodies(), &[invalid]);
        assert_eq!(doc.history_depth(), 0);
        let mesh = Body::imported_mesh(vec![[[0.,0.,0.], [1.,0.,0.], [0.,1.,0.]]]).unwrap();
        let doc = Document::from_bodies(vec![mesh.clone()]);
        model.pattern(&doc, doc.id_at(0), &kernel);
        model.pattern.kind = PatternKind::Row;
        model.pattern.count = 2;
        model.pattern.spacing = 20.;
        let copies = model.pattern_copies(&doc, &kernel).unwrap().unwrap();
        assert_eq!(copies, vec![mesh.moved(&Motion::translation([20.,0.,0.])).unwrap()]);
    }
}

#[test]
#[ignore = "manual timing of actual row/grid preview geometry; not GUI frame rate"]
fn benchmark_exact_pattern_preview_with_twenty_holes() {
    let body = move_fixture_with_holes();
    let doc = Document::from_bodies(vec![body.clone()]);
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        for kind in [PatternKind::Row, PatternKind::Grid] {
            let mut cold = Vec::new();
            let mut warm = Vec::new();
            let mut triangles = 0;
            for sample in 0..3 {
                // Fresh cache per sample, with the actual source already built
                // (the usual state when a visible model enters Pattern).
                let kernel = Kernel::with_engine(engine);
                let evaluated = kernel.evaluate(&body);
                let source = evaluated.as_ref().as_ref().unwrap();
                assert!(source.facts.valid && source.mesh.manifold);
                triangles = source.mesh.mesh.triangles.len();
                let mut model = Modeling::default();
                model.pattern(&doc, doc.id_at(0), &kernel);
                model.pattern.kind = kind;
                model.pattern.count = if kind == PatternKind::Row { 6 } else { 3 };
                model.pattern.count2 = 2;
                model.pattern.spacing = 120. + sample as f64 * 5.;
                model.pattern.spacing2 = 100. + sample as f64 * 5.;
                let start = std::time::Instant::now();
                let shown = model.preview(&doc, &kernel);
                cold.push(start.elapsed().as_secs_f64() * 1000.);
                assert_eq!(shown.len(), 6);
                for (_, copy) in &shown {
                    let facts = &kernel.evaluate(copy).as_ref().as_ref().unwrap().facts.clone();
                    assert!(facts.valid && (facts.volume - source.facts.volume).abs() < 1e-6);
                }
                for _ in 0..5 {
                    let start = std::time::Instant::now();
                    let repeated = model.preview(&doc, &kernel);
                    warm.push(start.elapsed().as_secs_f64() * 1000.);
                    assert_eq!(repeated, shown);
                }
                assert_eq!(doc.history_depth(), 0);
            }
            cold.sort_by(f64::total_cmp);
            warm.sort_by(f64::total_cmp);
            println!("{engine:?} {kind:?}: {triangles} triangles/source, 5 copies, cold ms {cold:?}; median {:.4}; warm median {:.4}", cold[1], warm[warm.len()/2]);
        }
    }
}

#[test]
fn long_move_previews_share_depth_without_shifting_the_camera() {
    let kernel = crate::test_engine::kernel();
    let doc = Document::from_bodies(vec![
        Body::new([0.; 3], [2.; 3]).unwrap(),
        Body::new([0.; 3], [2.; 3]).unwrap(),
    ]);
    let id = doc.id_at(0).unwrap();
    let still = doc.id_at(1).unwrap();
    for (perspective, z) in [(false, -60.), (false, 60.), (true, -60.), (true, 2.2)] {
        let camera = Camera {
            yaw: 0.,
            pitch: std::f32::consts::FRAC_PI_2,
            perspective,
            ..Camera::default()
        };
        let view = View::new(doc.bodies(), &camera, 1.);
        let mut model = Modeling::default();
        model.tool = Tool::Move { id, offset: [0., 0., z] };
        model.grip_drag = Some(GripDrag::Arrow {
            axis: 2,
            anchor: [0.; 2],
            per_mm: [0.125, 0.],
            start: 0.,
        });
        for fast in [true, false] {
            let (shown, translation) = model.viewport_preview(&doc, &kernel, fast);
            assert_eq!(translation.is_some(), fast);
            let shared = model.move_depth_view(view, &doc, &shown, translation, &kernel);
            let moved = Modeling::move_mesh_view(id, shared, translation);
            let stationary = Modeling::move_mesh_view(still, shared, translation);
            assert_eq!(shared.ray([0.2, -0.1]), view.ray([0.2, -0.1]));
            for at in [[0., 0., 0.], [2., 2., 2.]] {
                let world = [at[0], at[1], at[2] + z];
                let clip = moved.project(if fast { at } else { world });
                let at_rest = stationary.project(at);
                assert_eq!(clip[..2], view.project(world)[..2]);
                assert_eq!(at_rest[..2], view.project(at)[..2]);
                assert!((0.0..1.0).contains(&clip[2]), "perspective={perspective} z={z} fast={fast} {clip:?}");
                assert!((0.0..1.0).contains(&at_rest[2]));
                assert_eq!(moved.uniform().depth, stationary.uniform().depth);
                assert_eq!(clip[2] < at_rest[2], z > 0.);
            }
        }
    }
    assert_eq!(doc.history_depth(), 0);
}

#[test]
fn long_move_depth_contains_actual_extrusion_beyond_the_base_recipe() {
    let points = [[0., 0., 20.], [20., 0., 20.], [20., 20., 20.], [0., 20., 20.]];
    let moving = Body::new([0.; 3], [20.; 3]).unwrap().drawn()
        .with_feature(Feature::Extrude {
            profile: Profile { normal: [0., 0., 1.], curves: (0..4).map(|i| Curve::Line { a: points[i], b: points[(i+1)%4] }).collect() },
            distance: 100.,
        }).unwrap();
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let doc = Document::from_bodies(vec![moving.clone(), Body::new([30., 0., 0.], [10.; 3]).unwrap()]);
        let id = doc.id_at(0).unwrap();
        let still = doc.id_at(1).unwrap();
        let source = kernel.evaluate(&moving);
        let evaluated = source.as_ref().as_ref().unwrap();
        assert!(evaluated.facts.valid);
        assert!((evaluated.facts.upper[2] - 120.).abs() < 1e-6);
        assert_eq!(moving.bounds().1[2], 20.);
        // A correctly focused source fits at rest, so isolate clipping caused
        // by moving it along the view axis rather than initial framing.
        // Top orthographic moves towards the eye; bottom perspective moves
        // away from it. The latter must not alter the perspective near limit.
        for (perspective, pitch) in [(false, std::f32::consts::FRAC_PI_2), (true, -std::f32::consts::FRAC_PI_2)] {
            let camera = Camera {
                yaw: 0., pitch, perspective, focus: Some(([10., 10., 60.], 60.)), ..Camera::default()
            };
            let view = View::new(doc.bodies(), &camera, 1.);
            let offset = [0., 0., 400.];
            let mut model = Modeling::default();
            model.tool = Tool::Move { id, offset };
            model.grip_drag = Some(GripDrag::Arrow { axis: 2, anchor: [0.; 2], per_mm: [0.125, 0.], start: 0. });
            for fast in [true, false] {
                let (shown, translation) = model.viewport_preview(&doc, &kernel, fast);
                assert_eq!(translation.is_some(), fast);
                let cached = kernel.cached_shapes();
                let shared = model.move_depth_view(view, &doc, &shown, translation, &kernel);
                assert_eq!(kernel.cached_shapes(), cached, "depth calculation must reuse existing evaluated geometry");
                let preview = Modeling::move_mesh_view(id, shared, translation);
                for point in &evaluated.mesh.mesh.vertices {
                    let world: [f64; 3] = std::array::from_fn(|i| point[i] + offset[i]);
                    let clip = preview.project(if fast { *point } else { world });
                    assert_eq!(clip[..2], view.project(world)[..2]);
                    assert!((0.0..1.0).contains(&clip[2]), "{engine:?} fast={fast} world={world:?}, projected depth {}", clip[2]);
                }
                assert_eq!(shared.ray([0.2, -0.1]), view.ray([0.2, -0.1]));
                let unchanged = Modeling::move_mesh_view(still, shared, translation);
                assert!((0.0..1.0).contains(&unchanged.project([30., 0., 0.])[2]));
                assert_eq!(preview.uniform().depth, unchanged.uniform().depth);
            }
            assert_eq!(doc.history_depth(), 0);
        }
    }
}

/// A 40 × 30 mm board with a resistor and an LED, next to an unrelated box.
fn board_scene(kernel: &crate::test_engine::TestKernel) -> (Document, BodyId) {
    let mut doc = Document::default();
    doc.add(Body::new([-80.; 3], [5.; 3]).unwrap());
    let other = doc.id_at(0).unwrap();
    let mut pcb = cad_pcb::Pcb::rectangle(40., 30.);
    pcb.footprints.push(cad_pcb::library::part("R_0805", "R1", [10., 10.], 0.).unwrap());
    pcb.footprints.push(cad_pcb::library::part("LED_0805", "D1", [25., 15.], 0.).unwrap());
    crate::board::import(&mut doc, kernel, &cad_pcb::kicad::write(&pcb), "test").unwrap();
    (doc, other)
}

fn board_lows(doc: &Document) -> Vec<[f64; 3]> {
    crate::board::pieces(doc).iter().map(|(_, b)| b.bounds().0).collect()
}

/// The board body named after `reference`, and its shape.
fn board_part(doc: &Document, reference: &str) -> (BodyId, Body) {
    crate::board::pieces(doc)
        .into_iter()
        .find(|(id, _)| doc.body_info(*id).name.split(" · ").next() == Some(reference))
        .unwrap()
}

fn footprint(doc: &Document, reference: &str) -> cad_pcb::Footprint {
    crate::board::scene_board(doc).unwrap().footprint(reference).unwrap().clone()
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6)
}

#[test]
fn moving_or_turning_the_board_takes_every_part_along() {
    let kernel = crate::test_engine::kernel();
    let (mut doc, other) = board_scene(&kernel);
    let pieces = crate::board::pieces(&doc);
    assert_eq!(pieces.len(), 3);
    let before = board_lows(&doc);
    let board = pieces[0].0;
    let depth = doc.history_depth();

    let mut model = Modeling::default();
    model.tool = Tool::Move { id: board, offset: [5., 0., 2.] };
    // The preview already shows every piece moved.
    let shown = model.viewport_preview(&doc, &kernel, true);
    assert!(shown.1.is_none(), "a board takes the exact preview");
    for (id, low) in pieces.iter().map(|(id, _)| *id).zip(&before) {
        let body = &shown.0.iter().find(|(shown, _)| *shown == id).unwrap().1;
        let moved = body.bounds().0;
        assert!((moved[0] - low[0] - 5.).abs() < 1e-6 && (moved[2] - low[2] - 2.).abs() < 1e-6);
    }
    model.commit(&mut doc, &kernel);
    assert_eq!(doc.history_depth(), depth + 1, "one undo step");
    assert!(model.status.as_deref().unwrap().starts_with("Moved the circuit board by"));
    for (low, after) in before.iter().zip(board_lows(&doc)) {
        assert!((after[0] - low[0] - 5.).abs() < 1e-6, "{low:?} → {after:?}");
        assert!((after[2] - low[2] - 2.).abs() < 1e-6);
    }
    assert_eq!(doc.bodies()[doc.index_of(other).unwrap()].bounds().0, [-80.; 3]);
    // The board still knows where it is, so editing it later keeps the spot.
    let scene = crate::board::scene_board(&doc).unwrap();
    assert!(crate::board::frame(&doc, &scene).is_ok());

    model.tool = Tool::Rotate { id: board, axis: 2, angle: 90. };
    model.commit(&mut doc, &kernel);
    assert_eq!(doc.history_depth(), depth + 2);
    assert!(crate::board::frame(&doc, &scene).is_ok());
    // The parts' places on the board don't change.
    assert_eq!(footprint(&doc, "R1").at, [10., 10.]);
    assert!(doc.undo() && doc.undo());
    for (low, after) in before.iter().zip(board_lows(&doc)) {
        assert!(near(*low, after));
    }
}

#[test]
fn moving_a_part_moves_only_that_part_on_the_board() {
    let kernel = crate::test_engine::kernel();
    let (mut doc, other) = board_scene(&kernel);
    let before = board_lows(&doc);
    let (resistor, shape) = board_part(&doc, "R1");
    let led = footprint(&doc, "D1");
    let depth = doc.history_depth();

    let mut model = Modeling::default();
    // Lifting it off the board is dropped: a part only slides along it.
    model.tool = Tool::Move { id: resistor, offset: [5., 3., 2.] };
    let (shown, _) = model.viewport_preview(&doc, &kernel, true);
    for (id, low) in crate::board::pieces(&doc).iter().map(|(id, _)| *id).zip(&before) {
        let moved = shown.iter().find(|(shown, _)| *shown == id).unwrap().1.bounds().0;
        let expected = if id == resistor { [low[0] + 5., low[1] + 3., low[2]] } else { *low };
        assert!(near(moved, expected), "{moved:?} vs {expected:?}");
    }
    // A fast drag slides only the part's mesh, along the board.
    model.grip_drag = Some(GripDrag::Square { axis: 2, from: [0.; 3], start: [0.; 3] });
    assert_eq!(model.viewport_preview(&doc, &kernel, true).1, Some((resistor, [5., 3., 0.])));
    model.grip_drag = None;

    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    assert_eq!(doc.history_depth(), depth + 1, "one undo step");
    assert_eq!(model.status.as_deref(), Some("Moved R1 by (5, 3, 0) mm"));
    // The board file has the part in its new place; nothing else changed.
    assert_eq!(footprint(&doc, "R1").at, [15., 13.]);
    assert_eq!(footprint(&doc, "D1"), led);
    let (moved, now) = board_part(&doc, "R1");
    assert!(near(now.bounds().0, [shape.bounds().0[0] + 5., shape.bounds().0[1] + 3., shape.bounds().0[2]]));
    for (i, (low, after)) in before.iter().zip(board_lows(&doc)).enumerate() {
        if crate::board::pieces(&doc)[i].0 != moved {
            assert!(near(*low, after), "{low:?} → {after:?}");
        }
    }
    assert_eq!(doc.bodies()[doc.index_of(other).unwrap()].bounds().0, [-80.; 3]);
    // The tool stays on the part's new body, ready for the next move.
    assert!(matches!(model.tool, Tool::Move { id, .. } if id == moved));
    assert_eq!(model.committed, Some(moved));

    // One undo puts it back, in the file and in 3D.
    assert!(doc.undo());
    assert_eq!(footprint(&doc, "R1").at, [10., 10.]);
    for (low, after) in before.iter().zip(board_lows(&doc)) {
        assert!(near(*low, after));
    }
}

#[test]
fn turning_a_part_about_the_board_up_turns_only_that_part() {
    let kernel = crate::test_engine::kernel();
    let (mut doc, _) = board_scene(&kernel);
    let (resistor, shape) = board_part(&doc, "R1");
    let before = board_lows(&doc);
    let mut model = Modeling::default();
    model.tool = Tool::Rotate { id: resistor, axis: 2, angle: 90. };
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    assert_eq!(model.status.as_deref(), Some("Turned R1 90° about Z"));
    let fp = footprint(&doc, "R1");
    assert_eq!(fp.rotation_deg, 90.);
    // Turned about its own centre.
    let (_, now) = board_part(&doc, "R1");
    assert!(near(now.centre(), shape.centre()), "{:?} vs {:?}", now.centre(), shape.centre());
    let (low, high) = now.bounds();
    let (was_low, was_high) = shape.bounds();
    assert!(((high[0] - low[0]) - (was_high[1] - was_low[1])).abs() < 1e-6);
    // The board and the LED stay put.
    assert!(near(board_lows(&doc)[0], before[0]));
    assert_eq!(footprint(&doc, "D1").rotation_deg, 0.);

    // Tilting a part would lift it off the board, so the whole board turns.
    let (resistor, _) = board_part(&doc, "R1");
    let lows = board_lows(&doc);
    model.tool = Tool::Rotate { id: resistor, axis: 0, angle: 90. };
    model.commit(&mut doc, &kernel);
    assert!(model.status.as_deref().unwrap().starts_with("Turned the circuit board"));
    for (low, after) in lows.iter().zip(board_lows(&doc)) {
        assert!(!near(*low, after));
    }
    assert_eq!(footprint(&doc, "R1").rotation_deg, 90.);
}

#[test]
fn a_part_moves_along_a_board_that_was_placed_and_tilted() {
    let kernel = crate::test_engine::kernel();
    let (mut doc, _) = board_scene(&kernel);
    let board = crate::board::pieces(&doc)[0].0;
    let mut model = Modeling::default();
    // Stand the board up on its edge and move it away.
    model.tool = Tool::Rotate { id: board, axis: 2, angle: 30. };
    model.commit(&mut doc, &kernel);
    model.tool = Tool::Rotate { id: board, axis: 0, angle: 90. };
    model.commit(&mut doc, &kernel);
    model.tool = Tool::Move { id: board, offset: [100., 0., 20.] };
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);

    // The board's up is now -Y, so a push along Y is dropped.
    let (resistor, shape) = board_part(&doc, "R1");
    let board_low = board_lows(&doc)[0];
    model.tool = Tool::Move { id: resistor, offset: [3., 7., 4.] };
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    let (_, now) = board_part(&doc, "R1");
    let was = shape.bounds().0;
    assert!(near(now.bounds().0, [was[0] + 3., was[1], was[2] + 4.]), "{:?}", now.bounds().0);
    assert!(near(board_lows(&doc)[0], board_low));
    // On the board, that is the world move turned back by the board's turns.
    let (s, c) = 30f64.to_radians().sin_cos();
    let local = [c * 3. + s * 4., -s * 3. + c * 4.];
    let at = footprint(&doc, "R1").at;
    assert!((at[0] - 10. - local[0]).abs() < 1e-6 && (at[1] - 10. - local[1]).abs() < 1e-6, "{at:?}");

    // Turning about world Y (the board's down) turns the part the other way
    // on the board.
    let (resistor, shape) = board_part(&doc, "R1");
    model.tool = Tool::Rotate { id: resistor, axis: 1, angle: 45. };
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    assert_eq!(footprint(&doc, "R1").rotation_deg, 315.);
    let (_, now) = board_part(&doc, "R1");
    assert!(near(now.centre(), shape.centre()));
    // The rebuilt board is still where it was.
    assert!(near(board_lows(&doc)[0], board_low));
}

#[test]
fn a_renamed_part_is_still_found_by_its_place() {
    let kernel = crate::test_engine::kernel();
    let (mut doc, _) = board_scene(&kernel);
    let (led, _) = board_part(&doc, "D1");
    let mut info = doc.body_info(led);
    info.name = "Status light".into();
    doc.set_body_info(led, info);
    let mut model = Modeling::default();
    model.tool = Tool::Move { id: led, offset: [-2., 1., 0.] };
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    assert_eq!(footprint(&doc, "D1").at, [23., 16.]);
    assert_eq!(footprint(&doc, "R1").at, [10., 10.]);
}

#[test]
fn lifting_a_part_off_the_board_changes_nothing() {
    let kernel = crate::test_engine::kernel();
    let (mut doc, _) = board_scene(&kernel);
    let (resistor, shape) = board_part(&doc, "R1");
    let depth = doc.history_depth();
    let file = crate::board::export_text(&doc);
    let mut model = Modeling::default();
    // Straight up: the board's up, which a part can't move along.
    model.tool = Tool::Move { id: resistor, offset: [0., 0., 4.] };
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    assert_eq!(doc.history_depth(), depth, "no empty undo step");
    assert_eq!(crate::board::export_text(&doc), file);
    // The part keeps its body, so the selection and the tool stay on it.
    assert!(doc.index_of(resistor).is_some());
    assert_eq!(board_part(&doc, "R1").1.bounds(), shape.bounds());
    assert!(matches!(model.tool, Tool::Move { id, offset } if id == resistor && offset == [0.; 3]));
    assert_eq!(model.status.as_deref(), Some("R1 only slides along the board, so it stays put"));
}

#[test]
fn a_part_moved_to_infinity_leaves_the_board_file_readable() {
    let kernel = crate::test_engine::kernel();
    let (mut doc, _) = board_scene(&kernel);
    let (resistor, _) = board_part(&doc, "R1");
    let depth = doc.history_depth();
    let file = crate::board::export_text(&doc);
    let mut model = Modeling::default();
    for offset in [[f64::INFINITY, 0., 0.], [f64::NAN, 1., 0.], [2e6, 0., 0.]] {
        model.tool = Tool::Move { id: resistor, offset };
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_some(), "{offset:?}");
        assert_eq!(doc.history_depth(), depth);
        assert_eq!(crate::board::export_text(&doc), file);
        assert!(crate::board::scene_board(&doc).is_some());
    }
}

#[test]
fn a_part_under_the_board_moves_and_turns_on_its_own() {
    let kernel = crate::test_engine::kernel();
    let mut doc = Document::default();
    let mut pcb = cad_pcb::Pcb::rectangle(40., 30.);
    pcb.footprints.push(cad_pcb::library::part("R_0805", "R1", [10., 10.], 0.).unwrap());
    let mut chip = cad_pcb::library::part("SOIC-8", "U1", [25., 15.], 0.).unwrap();
    chip.side = cad_pcb::Side::Bottom;
    pcb.footprints.push(chip);
    crate::board::import(&mut doc, &kernel, &cad_pcb::kicad::write(&pcb), "test").unwrap();
    let (chip, shape) = board_part(&doc, "U1");
    assert!(shape.bounds().1[2] <= 1e-9, "it hangs under the board");
    let mut model = Modeling::default();
    model.tool = Tool::Move { id: chip, offset: [2., -3., -1.] };
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    let fp = footprint(&doc, "U1");
    assert_eq!((fp.at, fp.side), ([27., 12.], cad_pcb::Side::Bottom));
    let (chip, now) = board_part(&doc, "U1");
    let was = shape.bounds().0;
    assert!(near(now.bounds().0, [was[0] + 2., was[1] - 3., was[2]]), "{:?}", now.bounds().0);
    // A quarter turn about Z turns it the same way on the board.
    model.tool = Tool::Rotate { id: chip, axis: 2, angle: 90. };
    model.commit(&mut doc, &kernel);
    assert_eq!(model.error, None);
    assert_eq!(footprint(&doc, "U1").rotation_deg, 90.);
    let (_, turned) = board_part(&doc, "U1");
    assert!(near(turned.centre(), now.centre()));
    let (lo, hi) = turned.bounds();
    let (was_lo, was_hi) = now.bounds();
    assert!(((hi[0] - lo[0]) - (was_hi[1] - was_lo[1])).abs() < 1e-6);
    assert!((lo[2] - was_lo[2]).abs() < 1e-9 && hi[2] <= 1e-9, "still under the board");
    // The resistor on top stayed put.
    assert_eq!(footprint(&doc, "R1").at, [10., 10.]);
}

#[test]
fn flat_face_plane_reads_the_mesh() {
    use cad_model::Tessellator;
    let block = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap();
    let mesh = cad_model::BoxKernel.tessellate(&block);
    let mut flats = 0;
    for face in 0..mesh.faces.len() {
        if let Some((origin, normal)) = flat_face_plane(&mesh, FaceId(face)) {
            flats += 1;
            let length: f64 = normal.iter().map(|n| n * n).sum::<f64>().sqrt();
            assert!((length - 1.).abs() < 1e-9);
            // The origin lies on the face's own triangles' plane.
            assert!(origin.iter().all(|v| v.is_finite()));
        }
    }
    assert_eq!(flats, 6);
    assert!(flat_face_plane(&mesh, FaceId(99)).is_none());
}

#[test]
fn long_move_depth_contains_all_visible_board_pieces() {
    for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
        let kernel = Kernel::with_engine(engine);
        let mut doc = Document::from_bodies(vec![Body::new([0., 35., 0.], [3.; 3]).unwrap()]);
        let still = doc.id_at(0).unwrap();
        let mut pcb = cad_pcb::Pcb::rectangle(40., 30.);
        pcb.footprints.push(cad_pcb::library::part("R_0805", "R1", [10., 10.], 0.).unwrap());
        pcb.footprints.push(cad_pcb::library::part("LED_0805", "D1", [25., 15.], 0.).unwrap());
        crate::board::import(&mut doc, &kernel, &cad_pcb::kicad::write(&pcb), "test").unwrap();
        let pieces = crate::board::pieces(&doc);
        assert_eq!(pieces.len(), 3);
        let resistor = pieces[1].0;
        let hidden = pieces[2].0;
        let mut info = doc.body_info(hidden);
        info.visible = false;
        doc.set_body_info(hidden, info);
        let initial = doc.bodies().to_vec();
        let depth = doc.history_depth();
        // Both sides of the board are in frame before a long move down
        // the side-view depth axis.
        for (perspective, yaw, x) in [
            (false, std::f32::consts::FRAC_PI_2, 400.),
            (false, std::f32::consts::FRAC_PI_2, -400.),
            (true, std::f32::consts::FRAC_PI_2, 400.),
        ] {
            let camera = Camera {
                pitch: 0., yaw, perspective, focus: Some(([0.; 3], 40.)), ..Camera::default()
            };
            let view = View::new(doc.bodies(), &camera, 1.);
            let offset = [x, 0., 0.];
            let mut model = Modeling::default();
            model.tool = Tool::Move { id: resistor, offset };
            model.grip_drag = Some(GripDrag::Arrow {
                axis: 0, anchor: [0.; 2], per_mm: [0.125, 0.], start: 0.,
            });
            for fast in [true, false] {
                let (mut shown, translation) = model.viewport_preview(&doc, &kernel, fast);
                // A single part slides along the board, so the fast path may move its mesh.
                assert!(fast || translation.is_none());
                shown.retain(|(id, _)| doc.is_body_shown(*id));
                assert!(!shown.iter().any(|(id, _)| *id == hidden));
                let geometry: Vec<_> = shown.iter().map(|(id, body)| (*id, kernel.evaluate(body))).collect();
                let cached = kernel.cached_shapes();
                let shared = model.move_depth_view(view, &doc, &shown, translation, &kernel);
                assert_eq!(kernel.cached_shapes(), cached, "use same cached geometry as rendering");
                assert_eq!(shared.ray([0.2, -0.1]), view.ray([0.2, -0.1]));
                // An unrelated displayed recipe is not evaluated or included
                // in the Move range, even when its bounds are far away.
                let mut unrelated = shown.clone();
                unrelated.iter_mut().find(|(id, _)| *id == still).unwrap().1 =
                    Body::new([900., 0., 0.], [5.; 3]).unwrap();
                let unaffected = model.move_depth_view(view, &doc, &unrelated, translation, &kernel);
                assert_eq!(kernel.cached_shapes(), cached);
                assert_eq!(unaffected.uniform().depth, shared.uniform().depth);
                // The fast path moves a single part's mesh on the GPU, so the
                // exact geometry checks below apply to the full preview only.
                if translation.is_some() { continue; }
                // A hidden substrate is absent from the rendered list, so
                // only the visible resistor should extend the range.
                let mut resistor_only = shown.clone();
                resistor_only.retain(|(id, _)| *id != pieces[0].0);
                let selected = geometry.iter().find(|(id, _)| *id == resistor).unwrap().1.as_ref().as_ref().unwrap();
                let expected = view.including_depth_bounds(selected.facts.lower, selected.facts.upper);
                let actual = model.move_depth_view(view, &doc, &resistor_only, translation, &kernel);
                assert_eq!(actual.uniform().depth, expected.uniform().depth);
                for (id, evaluated) in &geometry {
                    let result = evaluated.as_ref().as_ref().unwrap();
                    assert!(result.facts.valid);
                    for point in &result.mesh.mesh.vertices {
                        let original = if *id == resistor { [point[0] - x, point[1], point[2]] } else { *point };
                        assert!((0. ..1.).contains(&view.project(original)[2]));
                        let clip = shared.project(*point);
                        assert_eq!(clip[..2], view.project(*point)[..2]);
                        assert!((0. ..1.).contains(&clip[2]), "{engine:?} perspective={perspective} fast={fast} body={id:?}, vertex {point:?}, projected depth {}", clip[2]);
                    }
                }
            }
        }
        assert_eq!(doc.bodies(), initial);
        assert_eq!(doc.history_depth(), depth);
    }
}

/// Undo pressed while a tool still shows its result (the fillet panel is open,
/// Enter not pressed yet) takes back only that result, and Redo brings it back.
/// Before, Undo threw the open edit away and then undid the step before it.
#[test]
fn undo_with_an_open_tool_takes_back_only_what_it_shows() {
    let kernel = crate::test_engine::kernel();
    let block = 1600.;
    let camera = Camera::default();
    // The vertical edge nearest the viewer, picked through the real hover path.
    let open_edge_tool = |model: &mut Modeling, doc: &mut Document, chamfer: bool| {
        let view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(doc, &kernel, view);
        let corner = [[0., 0.], [20., 0.], [20., 10.], [0., 10.]]
            .into_iter()
            .min_by(|a, b| {
                let depth = |c: &[f64; 2]| view.project([c[0], c[1], 4.])[2];
                depth(a).total_cmp(&depth(b))
            })
            .unwrap();
        let mid = cursor(view, [corner[0], corner[1], 4.]);
        if chamfer { model.chamfer(); } else { model.fillet(); }
        model.hover(mid, view, &shown, doc, &kernel, VIEWPORT, 10.);
        model.press(mid, view, &shown, doc, &kernel);
        assert!(matches!(model.tool, Tool::Fillet { .. }), "{:?}", model.error);
    };
    let open_hole = |model: &mut Modeling, doc: &mut Document| {
        let view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(doc, &kernel, view);
        model.hole();
        model.press(cursor(view, [10.2, 4.9, 8.]), view, &shown, doc, &kernel);
        assert!(matches!(model.tool, Tool::Hole(_)), "{:?}", model.error);
    };
    let open_move = |model: &mut Modeling, doc: &mut Document| {
        model.tool = Tool::Move { id: doc.id_at(0).unwrap(), offset: [5., 0., 0.] };
    };
    let cases: [(&str, &dyn Fn(&mut Modeling, &mut Document)); 4] = [
        ("fillet", &|m, d| open_edge_tool(m, d, false)),
        ("chamfer", &|m, d| open_edge_tool(m, d, true)),
        ("hole", &open_hole),
        ("move", &open_move),
    ];
    for (name, open) in cases {
        let mut doc = extruded_block(&kernel);
        assert_eq!((doc.bodies().len(), doc.history_depth()), (1, 1), "{name}");
        let made = doc.bodies().to_vec();
        let mut model = Modeling::default();
        open(&mut model, &mut doc);
        assert_eq!(doc.history_depth(), 1, "{name}: an open tool has not changed the scene yet");
        let shown = model.preview(&doc, &kernel);
        assert_ne!(shown[0].1, made[0], "{name}: the preview shows the edit");

        model.undo_or_redo(&mut doc, &kernel, true);
        assert_eq!(doc.bodies(), &made[..], "{name}: Undo keeps the block and drops only the edit");
        assert!(matches!(model.tool, Tool::Select), "{name}: the tool is closed");
        assert!(doc.can_redo(), "{name}: the edit can be redone");

        model.undo_or_redo(&mut doc, &kernel, false);
        assert_eq!(doc.bodies().len(), 1, "{name}");
        assert_eq!(doc.bodies()[0], shown[0].1, "{name}: Redo brings back what the tool showed");
        if name != "move" {
            assert!(volume(&doc, &kernel) < block - 1e-6, "{name}: material was removed");
        }

        // Two Undos: the edit, then the block. Two Redos bring both back in order.
        model.undo_or_redo(&mut doc, &kernel, true);
        assert_eq!(doc.bodies(), &made[..], "{name}");
        model.undo_or_redo(&mut doc, &kernel, true);
        assert!(doc.bodies().is_empty(), "{name}: the second Undo removes the block");
        model.undo_or_redo(&mut doc, &kernel, false);
        assert_eq!(doc.bodies(), &made[..], "{name}");
        model.undo_or_redo(&mut doc, &kernel, false);
        assert_eq!(doc.bodies()[0], shown[0].1, "{name}");
    }
}

/// With a tool open but nothing changed yet (only picking), Undo is the
/// ordinary Undo of the last step.
#[test]
fn undo_with_a_tool_open_but_nothing_shown_undoes_the_last_step() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let mut model = Modeling::default();
    model.fillet();
    model.undo_or_redo(&mut doc, &kernel, true);
    assert!(doc.bodies().is_empty());
    assert!(matches!(model.tool, Tool::Select));
    // A move that has not moved anything yet changes nothing either.
    model.undo_or_redo(&mut doc, &kernel, false);
    model.tool = Tool::Move { id: doc.id_at(0).unwrap(), offset: [0.; 3] };
    model.undo_or_redo(&mut doc, &kernel, true);
    assert!(doc.bodies().is_empty());
}

/// An open edit that cannot be made (fillet too big) is not applied: Undo
/// just closes the tool, leaving the block.
#[test]
fn undo_with_an_impossible_open_edit_only_closes_the_tool() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let made = doc.bodies().to_vec();
    let mut model = Modeling::default();
    model.tool = Tool::OffsetSolid { id: doc.id_at(0).unwrap(), distance: -50. };
    model.undo_or_redo(&mut doc, &kernel, true);
    assert_eq!(doc.bodies(), &made[..]);
    assert_eq!(doc.history_depth(), 1);
    assert!(!doc.can_redo());
    assert!(matches!(model.tool, Tool::Select));
}

/// A line clicked out but not finished is on screen, so Undo takes back that
/// line, not the block drawn before it; Redo brings the line back.
#[test]
fn undo_with_an_unfinished_sketch_line_takes_back_only_the_line() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let made = doc.bodies().to_vec();
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let mut model = Modeling::default();
    model.line();
    for p in [[30., 0., 0.], [40., 0., 0.], [40., 10., 0.]] {
        click(&mut model, &mut doc, &kernel, view, p);
    }
    assert_eq!(model.sketch_points.len(), 3, "{:?}", model.error);
    assert!(doc.curves().is_empty());
    model.undo_or_redo(&mut doc, &kernel, true);
    assert_eq!(doc.bodies(), &made[..], "the block stays");
    assert!(doc.curves().is_empty());
    assert!(model.sketch_points.is_empty());
    model.undo_or_redo(&mut doc, &kernel, false);
    assert_eq!(doc.curves().len(), 2, "Redo brings back both segments");
    assert_eq!(doc.bodies(), &made[..]);
    // One point alone is not a line yet: Undo drops the point and goes no further.
    model.undo_or_redo(&mut doc, &kernel, true);
    model.line();
    click(&mut model, &mut doc, &kernel, view, [30., 0., 0.]);
    model.undo_or_redo(&mut doc, &kernel, true);
    assert_eq!(doc.bodies(), &made[..]);
    assert!(model.sketch_points.is_empty());
}

/// A second box half drawn (height on screen, not clicked yet): Undo stops
/// drawing it and leaves the first block alone.
#[test]
fn undo_while_drawing_a_box_takes_back_only_that_box() {
    let kernel = crate::test_engine::kernel();
    let mut doc = extruded_block(&kernel);
    let made = doc.bodies().to_vec();
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let blank = Projection::default();
    let mut model = Modeling::default();
    model.rectangle();
    for p in [[30., 0., 0.], [40., 10., 0.]] {
        let at = cursor(view, p);
        model.motion(at, view);
        model.press(at, view, &blank, &mut doc, &kernel);
    }
    model.motion(cursor(view, [40., 10., 6.]), view);
    assert!(matches!(model.tool, Tool::Extrude { .. }));
    assert_eq!(doc.bodies().len(), 1);
    model.undo_or_redo(&mut doc, &kernel, true);
    assert_eq!(doc.bodies(), &made[..], "the first block stays");
    assert!(matches!(model.tool, Tool::Select));
    // The next Undo is the ordinary one.
    model.undo_or_redo(&mut doc, &kernel, true);
    assert!(doc.bodies().is_empty());
}
