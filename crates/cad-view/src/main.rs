mod camera;
mod commands;
mod files;
mod inspector;
mod modeling;
mod outliner;
mod render;
mod selection;
mod shape_tools;
mod simulation;
mod snapping;
mod snapshot;
mod workplanes;
use cad_model::Body;
use camera::Camera;
use commands::Action;
use modeling::Request;
use selection::Mode;
use std::{env, fs, path::PathBuf, sync::Arc};
use winit::{
    event::{ElementState, Event, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::EventLoop,
    keyboard::{Key, NamedKey},
    window::WindowBuilder,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1).peekable();
    let smoke = args.peek().is_some_and(|arg| arg == "--smoke");
    if smoke {
        args.next();
    }
    let opened = args.next().map(PathBuf::from);
    let scene = match &opened {
        Some(path) => fs::read_to_string(path)?,
        None if smoke => cad_io::DEMO.into(),
        None => "cadscene 1 mm".into(),
    };
    if args.next().is_some() {
        return Err("usage: cad-view [--smoke] [SCENE]".into());
    }
    let mut doc = cad_io::decode(&scene)?;
    let snapshot_dir = if env::current_exe()?
        .parent()
        .is_some_and(|p| p.ends_with("Contents/MacOS"))
    {
        std::path::PathBuf::from(env::var_os("HOME").ok_or("Missing home directory")?)
            .join("Documents/CAD Workbench")
    } else {
        env::current_dir()?
    };
    let mut files = files::Files::new(opened, snapshot_dir.clone());
    let mut title = files.title(&doc);
    // Command and Shift keys held, for shortcuts like Cmd+S.
    let mut held = winit::keyboard::ModifiersState::empty();
    let events = EventLoop::new()?;
    let window = Arc::new(
        WindowBuilder::new()
            .with_title(&title)
            .with_inner_size(winit::dpi::LogicalSize::new(1000., 680.))
            .build(&events)?,
    );
    let mut renderer = pollster::block_on(render::Renderer::new(window.clone()))?;
    let mut camera = Camera::default();
    let ctx = egui::Context::default();
    let mut ui = egui_winit::State::new(
        ctx.clone(),
        egui::ViewportId::ROOT,
        &events,
        Some(window.scale_factor() as f32),
        None,
    );
    let mut inspector = inspector::Inspector::default();
    let mut mode = Mode::default();
    let mut palette = commands::Palette::default();
    let mut simulation = simulation::Panel::default();
    let mut outliner = outliner::Outliner::default();
    let mut modeling = modeling::Modeling::default();
    if doc.bodies().is_empty() {
        modeling.rectangle();
    }
    // Evaluates drilled bodies with Open CASCADE and caches solid and mesh per shape.
    let kernel = cad_occt::OcctKernel::default();
    let mut cursor: Option<(f64, f64)> = None;
    let mut gesture = None;
    let mut displayed = camera::Projection::default();
    let mut workspace = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.));
    let mut preview_error = None;
    // Face under the pointer, lit slightly brighter.
    let mut hovered = None;
    window.request_redraw();
    events.run(move |event, target| {
        let Event::WindowEvent { event, .. } = event else {
            return;
        };
        let response = ui.on_window_event(&window, &event);
        if response.repaint {
            window.request_redraw();
        }
        let pixels = ctx.pixels_per_point();
        let view = camera::View::new(
            doc.bodies(),
            &camera,
            workspace.width().max(1.) / workspace.height().max(1.),
        )
        .including_workplane(doc.active_workplane());
        let clip = |(x, y): (f64, f64)| {
            [
                2. * (x as f32 / pixels - workspace.left()) / workspace.width().max(1.) - 1.,
                1. - 2. * (y as f32 / pixels - workspace.top()) / workspace.height().max(1.),
            ]
        };
        match event {
            WindowEvent::CloseRequested => target.exit(),
            WindowEvent::Resized(s) => {
                renderer.resize(s.width, s.height);
                window.request_redraw();
            }
            WindowEvent::Focused(false) | WindowEvent::CursorLeft { .. } => {
                gesture = None;
                cursor = None;
                if modeling.dragging() {
                    modeling.cancel();
                    window.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                if palette.is_open() {
                    return;
                }
                if modeling.active() {
                    if state == ElementState::Pressed && !response.consumed {
                        gesture = None;
                        if let Some(point) = cursor {
                            // On a body: the tool acts at once (face drags need the press).
                            // On empty space: wait. A drag orbits; a click goes to the tool
                            // on release, so rectangle corners can still go anywhere.
                            if camera::pick(&displayed, clip(point)).is_some() || modeling.grabs() {
                                modeling.press(clip(point), view, &displayed, &mut doc, &kernel);
                            } else {
                                gesture = Some((point, false));
                            }
                        }
                    } else if state == ElementState::Released && gesture.is_some() {
                        if let Some((point, false)) = gesture.take() {
                            if !response.consumed {
                                modeling.press(clip(point), view, &displayed, &mut doc, &kernel);
                            }
                        }
                    } else if state == ElementState::Released && modeling.dragging() {
                        if response.consumed {
                            modeling.cancel();
                        } else {
                            modeling.commit(&mut doc, &kernel);
                        }
                        inspector.reset(&doc);
                    }
                    window.request_redraw();
                    return;
                }
                if state == ElementState::Pressed {
                    gesture = cursor
                        .filter(|_| !response.consumed)
                        .map(|point| (point, false));
                } else if let Some((_, false)) = gesture.take() {
                    if !response.consumed {
                        if let Some((x, y)) = cursor {
                            let pos = clip((x, y));
                            match mode {
                                Mode::Sketch => {
                                    inspector.select(&doc, None);
                                    modeling.pick_curve(
                                        pos,
                                        view,
                                        &doc,
                                        [workspace.width() * pixels, workspace.height() * pixels],
                                    );
                                }
                                Mode::Edge => inspector.select_edge(
                                    &doc,
                                    selection::edge_at(
                                        pos,
                                        view,
                                        &displayed,
                                        &doc,
                                        &kernel,
                                        [workspace.width(), workspace.height()],
                                    ),
                                ),
                                Mode::Face => {
                                    let hit = camera::pick(&displayed, pos);
                                    inspector
                                        .select(&doc, hit.map(|hit| (hit, displayed.surface(hit))));
                                }
                                Mode::Body => {
                                    if let Some((body, _)) = camera::pick(&displayed, pos) {
                                        inspector.select_body(&doc, body);
                                    } else {
                                        inspector.select(&doc, None);
                                    }
                                }
                            }
                            window.request_redraw();
                        }
                    }
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                // Shift flips snapping while it is held.
                held = modifiers.state();
                modeling.snap.shift = held.shift_key();
                window.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let new = (position.x, position.y);
                if palette.is_open() {
                    cursor = Some(new);
                    return;
                }
                let orbiting = gesture.is_some_and(|(_, dragged)| dragged);
                let under =
                    (mode == Mode::Face && !response.consumed && !orbiting && !modeling.dragging())
                        .then(|| camera::pick(&displayed, clip(new)))
                        .flatten();
                if under != hovered {
                    hovered = under;
                    window.request_redraw();
                }
                if modeling.active() && !response.consumed {
                    modeling.motion(clip(new), view);
                    let viewport = [workspace.width() * pixels, workspace.height() * pixels];
                    let threshold = 10. * window.scale_factor() as f32;
                    modeling.hover(
                        clip(new),
                        view,
                        &displayed,
                        &doc,
                        &kernel,
                        viewport,
                        threshold,
                    );
                    window.request_redraw();
                }
                if let Some((start, dragged)) = gesture.as_mut() {
                    if let Some(previous) = cursor {
                        let scale = window.scale_factor();
                        let distance = (new.0 - start.0).hypot(new.1 - start.1) / scale;
                        if *dragged || distance >= 4.0 {
                            let from = if *dragged { previous } else { *start };
                            *dragged = true;
                            camera.yaw += ((new.0 - from.0) / scale) as f32 * 0.01;
                            camera.pitch = (camera.pitch
                                + ((new.1 - from.1) / scale) as f32 * 0.01)
                                .clamp(-1.55, 1.55);
                            window.request_redraw();
                        }
                    }
                }
                cursor = Some(new);
            }
            WindowEvent::MouseWheel { delta, .. } if !response.consumed && !palette.is_open() => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, v) => v,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 60.,
                };
                camera.zoom = (camera.zoom * (lines * 0.1).exp()).clamp(0.1, 12.);
                window.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                let key = match event.logical_key.as_ref() {
                    Key::Character(key) => key,
                    Key::Named(NamedKey::Escape) => "Esc",
                    Key::Named(NamedKey::Backspace) => "Backspace",
                    _ => return,
                };
                if held.super_key() && key.eq_ignore_ascii_case("k") {
                    gesture = None;
                    palette.toggle();
                } else if !palette.is_open() && !response.consumed {
                    let new_mode = match (held.super_key(), key) {
                        (false, "1") => Some(Mode::Sketch),
                        (false, "2") => Some(Mode::Edge),
                        (false, "3") => Some(Mode::Face),
                        (false, "4") => Some(Mode::Body),
                        _ => None,
                    };
                    if let Some(new_mode) = new_mode {
                        change_mode(&mut mode, new_mode, &mut modeling, &mut inspector, &doc);
                    } else if let Some(action) =
                        commands::shortcut(key, held.super_key(), held.shift_key())
                    {
                        execute(
                            action,
                            &mut modeling,
                            &mut inspector,
                            &mut doc,
                            &mut camera,
                            &kernel,
                            &snapshot_dir,
                        );
                    }
                }
                window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let size = window.inner_size();
                if size.width == 0 || size.height == 0 {
                    return;
                }
                let mut render_view = view;
                let mut selected_command = None;
                let mut output = ctx.run(ui.take_egui_input(&window), |ctx| {
                    modeling.toolbar(ctx, movable(&doc, &inspector));
                    modeling.status_bar(ctx, preview_error.as_deref());
                    egui::SidePanel::right("inspector")
                        .exact_width(170.)
                        .resizable(false)
                        .show(ctx, |ui| {
                            ui.add_space(8.);
                            ui.horizontal_wrapped(|ui| {
                                for (number, option) in [1, 2, 3, 4].into_iter().zip(Mode::ALL) {
                                    if ui
                                        .selectable_label(mode == option, option.label())
                                        .on_hover_text(format!(
                                            "{} selection · {number}",
                                            option.label()
                                        ))
                                        .clicked()
                                    {
                                        change_mode(
                                            &mut mode,
                                            option,
                                            &mut modeling,
                                            &mut inspector,
                                            &doc,
                                        );
                                    }
                                }
                            });
                            // Long hints and errors wrap inside the narrow panel.
                            ui.style_mut().wrap = Some(true);
                            let panel_width = ui.available_width();
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    // Without a cap the scroll area lets text run past the panel.
                                    ui.set_max_width(panel_width);
                                    if palette.is_open() {
                                        return;
                                    }
                                    if modeling.active() {
                                        ui.heading("Tool");
                                        ui.separator();
                                        preview_error = modeling.controls(ui, &mut doc, &kernel);
                                    } else {
                                        preview_error = None;
                                        ui.heading("Inspector");
                                        ui.separator();
                                        inspector.draw(ui, &mut doc, &kernel);
                                    }
                                });
                        });
                    let old_plane = doc.active_workplane().map(|p| (p.axis(), p.offset()));
                    if let Some(id) = outliner.draw(ctx, &mut doc, inspector.selected()) {
                        modeling.cancel();
                        inspector.select_body(&doc, id);
                    }
                    if old_plane != doc.active_workplane().map(|p| (p.axis(), p.offset())) {
                        modeling.workplane_changed();
                        ctx.request_repaint();
                    }
                    if let Some(id) = modeling.committed.take() {
                        inspector.select_body(&doc, id);
                        ctx.request_repaint();
                    }
                    workspace = ctx.available_rect();
                    render_view = camera::View::new(
                        doc.bodies(),
                        &camera,
                        workspace.width().max(1.) / workspace.height().max(1.),
                    )
                    .including_workplane(doc.active_workplane());
                    modeling.overlay(ctx, &doc, workspace, render_view);
                    simulation.show(ctx, &doc, inspector.selected());
                    let palette_was_open = palette.is_open();
                    selected_command = palette.show(ctx);
                    if palette_was_open && !palette.is_open() {
                        ctx.request_repaint();
                    }
                });
                ui.handle_platform_output(&window, std::mem::take(&mut output.platform_output));
                if let Some(action) = selected_command {
                    execute(
                        action,
                        &mut modeling,
                        &mut inspector,
                        &mut doc,
                        &mut camera,
                        &kernel,
                        &snapshot_dir,
                    );
                    window.request_redraw();
                }
                if let Some(request) = modeling.take_request() {
                    let message = match request {
                        Request::Undo | Request::Redo => {
                            modeling.cancel();
                            if request == Request::Undo {
                                doc.undo();
                            } else {
                                doc.redo();
                            }
                            inspector.reset(&doc);
                            None
                        }
                        Request::Open => {
                            let message = files.open(&mut doc);
                            if message.is_some() {
                                modeling.cancel();
                                inspector.select(&doc, None);
                                camera = Camera::default();
                                outliner = outliner::Outliner::default();
                            }
                            message
                        }
                        Request::Fillet | Request::Chamfer => {
                            let action = if request == Request::Fillet {
                                Action::Fillet
                            } else {
                                Action::Chamfer
                            };
                            execute(
                                action,
                                &mut modeling,
                                &mut inspector,
                                &mut doc,
                                &mut camera,
                                &kernel,
                                &snapshot_dir,
                            );
                            None
                        }
                        Request::Simulation => {
                            simulation.toggle();
                            None
                        }
                        Request::CommandPalette => {
                            gesture = None;
                            palette.toggle();
                            None
                        }
                        Request::Save => files.save(&doc, false),
                        Request::SaveAs => files.save(&doc, true),
                        Request::ExportStl => files.export_stl(&doc, &kernel),
                        Request::ExportStep => files.export_step(&doc, &kernel),
                        Request::ImportStep => files.import_step(&mut doc, &kernel),
                        Request::Pattern(selected) => {
                            modeling.pattern(&doc, selected);
                            None
                        }
                    };
                    if message.is_some() {
                        modeling.status = message;
                    }
                    window.request_redraw();
                }
                if files.title(&doc) != title {
                    title = files.title(&doc);
                    window.set_title(&title);
                }
                // A new body being extruded has no id in the document yet; the
                // preview gives it the next one.
                let mut shown: Vec<(cad_model::BodyId, cad_model::Body)> = if modeling.active() {
                    modeling.preview(&doc, &kernel)
                } else {
                    doc.ids().zip(inspector.preview(&doc)).collect()
                };
                // Hidden bodies and layers are not drawn (a new body's preview has no
                // outliner entry yet and is always shown).
                shown.retain(|(id, _)| doc.index_of(*id).is_none() || doc.is_body_shown(*id));
                let mut points = camera::project_scene(
                    shown.iter().map(|(id, body)| (*id, body)),
                    &kernel,
                    render_view,
                    inspector.selected().filter(|_| {
                        inspector.selected_edge().is_none() && inspector.selected_face().is_none()
                    }),
                    hovered.filter(|_| mode == Mode::Face),
                );
                if modeling.grid {
                    let active = doc
                        .active_workplane()
                        .filter(|_| !modeling.uses_ground_grid());
                    let lines = active.map_or_else(
                        || render_view.grid(camera.zoom),
                        |plane| render_view.grid_on(camera.zoom, plane.axis(), plane.offset()),
                    );
                    points.lines.extend(lines);
                }
                // Locked bodies are drawn but can't be picked.
                points.locked = doc.ids().filter(|&id| doc.is_body_locked(id)).collect();
                if !modeling.active() {
                    if let Some((id, face)) = inspector.selected_face() {
                        if !points.locked.contains(&id) {
                            points.highlight_face((id, face));
                        }
                    }
                    if let Some(edge) = inspector.selected_edge() {
                        points
                            .lines
                            .extend(edge.highlight(&doc, &kernel, render_view));
                    }
                }
                points
                    .lines
                    .extend(camera::curve_lines(&doc.visible_curves(), render_view));
                points.lines.extend(modeling.face_lines(render_view));
                points.lines.extend(simulation.overlay_lines(
                    &doc,
                    inspector.selected(),
                    render_view,
                ));
                match renderer.draw(&points, workspace, &ctx, output) {
                    Ok(()) if smoke => {
                        println!(
                            "Presented {} triangles from {} bodies",
                            points.vertices.len() / 3,
                            doc.bodies().len()
                        );
                        for (index, body) in doc.bodies().iter().enumerate() {
                            if body.cutter().is_some() || !body.features().is_empty() {
                                let summary = inspector::solid_summary(body, &kernel);
                                println!("Body {}: {}", index + 1, summary.join("; "));
                            }
                        }
                        println!("Boolean operations run: {}", kernel.booleans());
                        target.exit();
                    }
                    Ok(()) => displayed = points,
                    Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                        renderer.resize(size.width, size.height);
                        window.request_redraw();
                    }
                    Err(wgpu::SurfaceError::Timeout) => window.request_redraw(),
                    Err(wgpu::SurfaceError::OutOfMemory) => {
                        eprintln!("renderer out of memory");
                        target.exit();
                    }
                }
            }
            _ => {}
        }
    })?;
    Ok(())
}

/// The selected body, if it can be moved: shown and not locked.
fn movable(
    doc: &cad_model::Document,
    inspector: &inspector::Inspector,
) -> Option<cad_model::BodyId> {
    inspector
        .selected()
        .filter(|&id| doc.is_body_shown(id) && !doc.is_body_locked(id))
}

fn change_mode(
    mode: &mut Mode,
    new_mode: Mode,
    modeling: &mut modeling::Modeling,
    inspector: &mut inspector::Inspector,
    doc: &cad_model::Document,
) {
    modeling.cancel();
    if *mode != new_mode {
        *mode = new_mode;
        inspector.select(doc, None);
    }
}

fn execute(
    action: Action,
    modeling: &mut modeling::Modeling,
    inspector: &mut inspector::Inspector,
    doc: &mut cad_model::Document,
    camera: &mut Camera,
    kernel: &cad_occt::OcctKernel,
    snapshot_dir: &std::path::Path,
) {
    match action {
        Action::Request(request) => modeling.ask(request),
        Action::Select => modeling.cancel(),
        Action::Line
        | Action::Circle
        | Action::Arc
        | Action::Extrude
        | Action::Revolve
        | Action::Loft
        | Action::Sweep
        | Action::Pipe
        | Action::Rectangle
        | Action::SketchRectangle
        | Action::Polygon
        | Action::Pull
        | Action::Hole
        | Action::Shell => {
            inspector.select(doc, None);
            match action {
                Action::Line => modeling.line(),
                Action::Circle => modeling.circle(),
                Action::Arc => modeling.arc(),
                Action::Extrude => modeling.extrude_sketch(),
                Action::Revolve => modeling.profile_solid(shape_tools::ShapeKind::Revolve),
                Action::Loft => modeling.profile_solid(shape_tools::ShapeKind::Loft),
                Action::Sweep => modeling.profile_solid(shape_tools::ShapeKind::Sweep),
                Action::Pipe => modeling.profile_solid(shape_tools::ShapeKind::Pipe),
                Action::Rectangle => modeling.rectangle(),
                Action::SketchRectangle => modeling.rect_sketch(),
                Action::Polygon => modeling.polygon(),
                Action::Pull => modeling.pull(),
                Action::Hole => modeling.hole(),
                Action::Shell => modeling.shell(),
                _ => unreachable!(),
            }
        }
        Action::Fillet | Action::Chamfer => {
            let edge = inspector.selected_edge();
            inspector.select(doc, None);
            if action == Action::Fillet {
                modeling.fillet();
            } else {
                modeling.chamfer();
            }
            if let Some(edge) = edge {
                modeling.use_selected_edge(doc, kernel, edge);
            }
        }
        Action::Pattern => modeling.pattern(doc, movable(doc, inspector)),
        Action::Move => modeling.move_body(movable(doc, inspector)),
        Action::Rotate => modeling.rotate_body(movable(doc, inspector)),
        Action::Combine => modeling.combine(movable(doc, inspector)),
        Action::Measure => modeling.measure_tool(),
        Action::Grid => modeling.grid = !modeling.grid,
        Action::Snap => modeling.snap.on = !modeling.snap.on,
        Action::ResetView => *camera = Camera::default(),
        Action::AddBlock => {
            let x = doc.bodies().len() as f64 * 16.;
            if let Ok(body) = Body::new([x, 8., 5.], [12., 12., 12.]) {
                doc.add(body);
            }
        }
        Action::Delete => {
            if let Some(index) = modeling.selected_curve.take() {
                modeling.status = doc.remove_curves(&[index]).map_or_else(
                    |error| Some(error.into()),
                    |()| Some("Deleted a sketch curve".into()),
                );
                return;
            }
            let precise =
                inspector.selected_edge().is_some() || inspector.selected_face().is_some();
            if precise {
                inspector.select(doc, None);
                modeling.status = Some("Select a whole body to delete it.".into());
            } else {
                inspector.delete(doc);
            }
        }
        Action::Snapshot | Action::Obj => {
            let obj = action == Action::Obj;
            modeling.status = Some(
                match fs::create_dir_all(snapshot_dir)
                    .and_then(|()| snapshot::save(doc, kernel, obj, snapshot_dir))
                {
                    Ok(path) => format!("Saved {}", path.display()),
                    Err(error) => format!("Save failed: {error}"),
                },
            );
        }
    }
}
