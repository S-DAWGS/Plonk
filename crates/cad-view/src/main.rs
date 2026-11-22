mod camera;
mod commands;
mod files;
mod flow;
mod inspector;
#[cfg(target_os = "macos")]
mod mac_menu;
mod modeling;
mod outliner;
mod render;
mod selection;
mod shape_tools;
mod simulation;
mod snapping;
mod snapshot;
mod stress;
mod theme;
mod wind;
mod workplanes;
use cad_model::{Body, BodyId, Document, Motion};
use camera::Camera;
use commands::Action;
use modeling::Request;
use selection::Mode;
use std::{env, fs, path::PathBuf, sync::Arc};
use winit::{
    event::{ElementState, Event, MouseButton, MouseScrollDelta, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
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
    let mut event_builder = EventLoopBuilder::<i32>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        event_builder.with_default_menu(false);
    }
    let events = event_builder.build()?;
    #[cfg(target_os = "macos")]
    let native_events = events.create_proxy();
    let window = Arc::new(
        WindowBuilder::new()
            .with_title(&title)
            .with_theme(Some(winit::window::Theme::Dark))
            .with_inner_size(winit::dpi::LogicalSize::new(1000., 680.))
            .with_min_inner_size(winit::dpi::LogicalSize::new(740., 480.))
            .build(&events)?,
    );
    let mut renderer = pollster::block_on(render::Renderer::new(window.clone()))?;
    let mut camera = Camera::default();
    let ctx = egui::Context::default();
    theme::apply(&ctx);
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
    let mut show_layers = true;
    let mut show_inspector = true;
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
    let mut displayed_view = None;
    window.request_redraw();
    events.run(move |event, target| {
        #[cfg(target_os = "macos")]
        if matches!(event, Event::NewEvents(StartCause::Init)) {
            mac_menu::install(native_events.clone());
        }
        if let Event::UserEvent(tag) = event {
            let request = match tag {
                1 => Some(Request::Open),
                2 => Some(Request::Save),
                3 => Some(Request::SaveAs),
                4 => Some(Request::ImportStep),
                5 => Some(Request::ExportStl),
                6 => Some(Request::ExportStep),
                7 => Some(Request::Undo),
                8 => Some(Request::Redo),
                15 => Some(Request::CommandPalette),
                _ => None,
            };
            if let Some(request) = request {
                modeling.ask(request);
            }
            match tag {
                9 => show_layers = !show_layers,
                10 => {
                    if simulation.open {
                        simulation.toggle();
                    } else {
                        show_inspector = !show_inspector;
                    }
                }
                11 => modeling.grid = !modeling.grid,
                12 => modeling.snap.on = !modeling.snap.on,
                13 => camera = Camera::default(),
                14 => theme::toggle_transparency(&ctx),
                _ => {}
            }
            window.request_redraw();
            return;
        }
        if let Event::NewEvents(StartCause::ResumeTimeReached { .. }) = event {
            target.set_control_flow(ControlFlow::Wait);
            window.request_redraw();
        }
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
        let view = simulation.fit(view);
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
                hovered = None;
                modeling.clear_placement_hover();
                window.request_redraw();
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
                            if simulation.showing_stress() && simulation.stress.picking() {
                                if let Some((last_view, last_workspace)) = displayed_view {
                                    if last_workspace == workspace {
                                        simulation.stress.click(pos, last_view, &displayed, &doc);
                                    }
                                }
                                window.request_redraw();
                                return;
                            }
                            if simulation.showing_inlet() && simulation.inlet.is_picking() {
                                if let Some((last_view, last_workspace)) = displayed_view {
                                    if last_workspace == workspace {
                                        simulation.inlet.click(pos, last_view, &displayed, &doc);
                                    }
                                }
                                window.request_redraw();
                                return;
                            }
                            if simulation.moving_preview() {
                                return;
                            }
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
                if let Some(point) = cursor.filter(|&(x, y)| {
                    modeling.placing_body()
                        && workspace.contains(egui::pos2(x as f32 / pixels, y as f32 / pixels))
                }) {
                    modeling.hover(
                        clip(point),
                        view,
                        &displayed,
                        &doc,
                        &kernel,
                        [workspace.width() * pixels, workspace.height() * pixels],
                        10. * window.scale_factor() as f32,
                    );
                }
                window.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let new = (position.x, position.y);
                if palette.is_open() {
                    cursor = Some(new);
                    return;
                }
                let orbiting = gesture.is_some_and(|(_, dragged)| dragged);
                let inside =
                    workspace.contains(egui::pos2(new.0 as f32 / pixels, new.1 as f32 / pixels));
                let under = (!simulation.moving_preview()
                    && mode == Mode::Face
                    && inside
                    && !response.consumed
                    && !orbiting
                    && !modeling.dragging())
                .then(|| camera::pick(&displayed, clip(new)))
                .flatten();
                if under != hovered {
                    hovered = under;
                    window.request_redraw();
                }
                if modeling.active() && inside && !response.consumed {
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
                } else if modeling.clear_placement_hover() {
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
                if key == "Esc" && simulation.showing_stress() && simulation.stress.picking() {
                    simulation.stress.cancel_pick();
                } else if key == "Esc"
                    && simulation.showing_inlet()
                    && simulation.inlet.is_picking()
                {
                    simulation.inlet.cancel_pick();
                } else if held.super_key() && key.eq_ignore_ascii_case("k") {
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
                    let controls = modeling.toolbar(
                        ctx,
                        simulation.open,
                        [show_layers, show_inspector],
                        [doc.can_undo(), doc.can_redo()],
                    );
                    if controls.layers {
                        show_layers = !show_layers;
                    }
                    if controls.inspector {
                        show_inspector = !show_inspector;
                    }
                    if modeling.active() {
                        simulation.open = false;
                        simulation.inlet.cancel_pick();
                    }
                    modeling.status_bar(ctx, preview_error.as_deref());
                    if show_inspector || simulation.open || modeling.active() {
                        egui::SidePanel::right(if simulation.open {
                            "simulation-inspector"
                        } else {
                            "model-inspector"
                        })
                        .default_width(if simulation.open { 275. } else { 205. })
                        .width_range(185. ..=365.)
                        .resizable(true)
                        .show_separator_line(false)
                        .frame(theme::sidebar_frame(ctx))
                        .show(ctx, |ui| {
                            if !simulation.open {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.;
                                    ui.spacing_mut().button_padding.x = 4.;
                                    for (number, option) in [1, 2, 3, 4].into_iter().zip(Mode::ALL)
                                    {
                                        if ui
                                            .selectable_label(
                                                mode == option,
                                                egui::RichText::new(option.label()).size(12.),
                                            )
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
                            }
                            // Long hints and errors wrap inside the narrow panel.
                            ui.style_mut().wrap = Some(true);
                            let panel_width = ui.available_width() - 6.;
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    // Without a cap the scroll area lets text run past the panel.
                                    ui.set_max_width(panel_width);
                                    if palette.is_open() {
                                        return;
                                    }
                                    if simulation.open {
                                        preview_error = None;
                                        simulation.show(ui, &doc, inspector.selected(), &kernel);
                                    } else if modeling.active() {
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
                    }
                    let old_plane = doc.active_workplane().map(|p| (p.axis(), p.offset()));
                    if let Some(id) = show_layers
                        .then(|| outliner.draw(ctx, &mut doc, inspector.selected()))
                        .flatten()
                    {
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
                    if !simulation.open {
                        modeling.tool_shelf(ctx, workspace, movable(&doc, &inspector));
                    }
                    let timeline_visible = simulation.timeline(ctx, workspace);

                    render_view = camera::View::new(
                        doc.bodies(),
                        &camera,
                        workspace.width().max(1.) / workspace.height().max(1.),
                    )
                    .including_workplane(doc.active_workplane());
                    render_view = simulation.fit(render_view);
                    if (modeling.placing_body()
                        || simulation.showing_inlet() && simulation.inlet.is_picking()
                        || simulation.showing_stress() && simulation.stress.picking())
                        && ctx
                            .input(|i| i.pointer.hover_pos())
                            .is_some_and(|p| workspace.contains(p))
                    {
                        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                    }
                    modeling.overlay(ctx, &doc, workspace, render_view, timeline_visible);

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
                                simulation.inlet = flow::Preview::default();
                                simulation.wind = wind::Panel::default();
                                simulation.stress = stress::Panel::default();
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
                        Request::Center => {
                            execute(
                                Action::Center,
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
                            modeling.cancel();
                            simulation.inlet.cancel_pick();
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
                #[cfg(target_os = "macos")]
                mac_menu::update([
                    doc.can_undo() && !ctx.wants_keyboard_input(),
                    doc.can_redo() && !ctx.wants_keyboard_input(),
                    show_layers,
                    show_inspector || simulation.open || modeling.active(),
                    modeling.grid,
                    modeling.snap.on,
                    theme::opaque_controls(&ctx),
                ]);
                if files.title(&doc) != title {
                    title = files.title(&doc);
                    window.set_title(&title);
                }
                // A new body being extruded has no id in the document yet; the
                // preview gives it the next one.
                let mut shown: Vec<(cad_model::BodyId, cad_model::Body)> = if modeling.active() {
                    modeling.preview(&doc, &kernel)
                } else if simulation.open {
                    doc.ids().zip(doc.bodies().iter().cloned()).collect()
                } else {
                    doc.ids().zip(inspector.preview(&doc)).collect()
                };
                // Hidden bodies and layers are not drawn (a new body's preview has no
                // outliner entry yet and is always shown).
                shown.retain(|(id, _)| doc.index_of(*id).is_none() || doc.is_body_shown(*id));
                let mut points = camera::project_scene(
                    shown.iter().map(|(id, body)| (*id, body)),
                    &kernel,
                    |id| modeling.placement_view(id, simulation.model_view(render_view, id)),
                    inspector.selected().filter(|_| {
                        inspector.selected_edge().is_none() && inspector.selected_face().is_none()
                    }),
                    hovered.filter(|_| mode == Mode::Face && !simulation.moving_preview()),
                );
                if modeling.grid {
                    let active = doc
                        .active_workplane()
                        .filter(|_| !modeling.uses_ground_grid());
                    let window_rect = ctx.screen_rect();
                    let to_clip = |point: egui::Pos2| {
                        [
                            2. * (point.x - workspace.left()) / workspace.width().max(1.) - 1.,
                            1. - 2. * (point.y - workspace.top()) / workspace.height().max(1.),
                        ]
                    };
                    let bounds = [
                        to_clip(window_rect.left_bottom()),
                        to_clip(window_rect.right_top()),
                    ];
                    let (axis, offset) = active.map_or((cad_model::PlaneAxis::XY, 0.), |plane| {
                        (plane.axis(), plane.offset())
                    });
                    points.background_grid = render_view.grid_on(bounds, axis, offset);
                }
                // Locked bodies are drawn but can't be picked.
                points.locked = doc.ids().filter(|&id| doc.is_body_locked(id)).collect();
                if !modeling.active() && !simulation.moving_preview() {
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
                let face =
                    if mode == Mode::Face && !modeling.active() && !simulation.moving_preview() {
                        hovered.or_else(|| inspector.selected_face())
                    } else {
                        None
                    };
                points
                    .lines
                    .extend(modeling.face_lines(&doc, &kernel, face, render_view));
                if simulation.showing_stress() {
                    simulation.stress.decorate(&doc, &mut points, render_view);
                }
                points.lines.extend(simulation.overlay_lines(
                    &doc,
                    &kernel,
                    render_view,
                    ctx.input(|i| i.time),
                ));
                if simulation.wants_redraw() {
                    target.set_control_flow(ControlFlow::WaitUntil(
                        std::time::Instant::now() + std::time::Duration::from_millis(33),
                    ));
                } else {
                    target.set_control_flow(ControlFlow::Wait);
                }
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
                    Ok(()) => {
                        displayed = points;
                        displayed_view = Some((render_view, workspace));
                    }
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
        Action::Center => {
            let selected = movable(doc, inspector);
            modeling.cancel();
            modeling.status = Some(match selected {
                Some(id) => match center_body(doc, kernel, id) {
                    Ok(()) => "Centered on the XY origin".into(),
                    Err(error) => format!("Could not center body: {error}"),
                },
                None => "Select an unlocked body to center it.".into(),
            });
            if let Some(id) = selected {
                inspector.select_body(doc, id);
            }
        }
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

fn center_body(
    doc: &mut Document,
    kernel: &cad_occt::OcctKernel,
    id: BodyId,
) -> Result<(), String> {
    let index = doc.index_of(id).ok_or("body no longer exists")?;
    let body = &doc.bodies()[index];
    let evaluated = kernel.evaluate(body);
    let solid = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
    let shift = |axis: usize| -0.5 * (solid.facts.lower[axis] + solid.facts.upper[axis]);
    let (x, y) = (shift(0), shift(1));
    if x.abs().max(y.abs()) <= 1e-8 {
        return Ok(());
    }
    let moved = body.moved(&Motion::translation([x, y, 0.]))?;
    doc.modify(id, moved)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_preserves_height_and_history_by_id() {
        let original = Body::new([10., -4., 7.], [12., 6., 8.]).unwrap();
        let mut doc = Document::from_bodies(vec![original.clone()]);
        let id = doc.id_at(0).unwrap();
        let kernel = cad_occt::OcctKernel::default();
        center_body(&mut doc, &kernel, id).unwrap();
        assert_eq!(doc.bodies()[0].origin(), [-6., -3., 7.]);
        center_body(&mut doc, &kernel, id).unwrap();
        assert_eq!(doc.history_depth(), 1);
        assert!(doc.undo());
        assert_eq!(doc.bodies(), &[original]);
        assert!(doc.redo());
        assert_eq!(
            doc.bodies()[doc.index_of(id).unwrap()].origin(),
            [-6., -3., 7.]
        );
    }
}
