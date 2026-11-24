mod animation;
mod ar_export;
mod board;
mod board_editor;
mod camera;
mod commands;
mod display;
mod display_mesh;
mod enclosure;
mod files;
mod fit_check;
mod flow;
mod history;
mod inspector;
#[cfg(target_os = "macos")]
mod mac_menu;
mod modeling;
mod motion_studio;
mod outliner;
mod part_tester;
mod print;
mod print_profile;
#[cfg(target_os = "macos")]
mod recent_menu;
mod recovery;
mod render;
mod schematic;
mod scratch;
mod selection;
mod shape_tools;
mod simulation;
mod snapping;
mod snapshot;
mod stress;
mod theme;
mod thermal;
mod wind;
mod workplanes;
use cad_model::{Body, BodyId, Document, Motion};
use camera::Camera;
use commands::Action;
use display::DisplayMode;
use modeling::Request;
use selection::Mode;
use std::{env, fs, path::PathBuf, sync::Arc};
use winit::{
    event::{ElementState, Event, MouseButton, MouseScrollDelta, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    keyboard::{Key, NamedKey},
    window::WindowBuilder,
};

/// Choices from the native Mac menu bar, delivered to the event loop.
enum AppEvent {
    /// A menu bar command; the numbers are the item tags in `mac_menu.m`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Menu(i32),
    /// File → Open Recent, Export → Face as DXF and Import DXF as Sketch.
    #[cfg(target_os = "macos")]
    File(recent_menu::FileCommand),
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1).peekable();
    let smoke = args.peek().is_some_and(|arg| arg == "--smoke");
    if smoke {
        args.next();
    }
    let mut opened = args.next().map(PathBuf::from);
    let mut electronics = board_editor::Workspace::default();
    // The scene's board as the Electronics workspace last loaded it, to tell
    // whether it was edited there; and whether that workspace is showing.
    let mut electronics_loaded: Option<cad_pcb::Pcb> = None;
    let mut was_electronics = false;
    if opened
        .as_ref()
        .and_then(|p| p.extension())
        .is_some_and(|ext| ext == "cassch")
    {
        electronics.open_schematic(opened.take().unwrap());
    }
    let scene = match &opened {
        Some(path) => fs::read_to_string(path)?,
        None if smoke => cad_io::DEMO.into(),
        None => "cadscene 1 mm".into(),
    };
    if args.next().is_some() {
        return Err("usage: cad-view [--smoke] [SCENE|SCHEMATIC.cassch]".into());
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
    let mut files = files::Files::new(opened, snapshot_dir.clone(), &doc);
    let mut recovery = files.recovery_candidates();
    let mut recovery_error = None;
    let mut display_mode = DisplayMode::default();
    let mut title = files.title(&doc);
    // Command and Shift keys held, for shortcuts like Cmd+S.
    let mut held = winit::keyboard::ModifiersState::empty();
    let mut event_builder = EventLoopBuilder::<AppEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        event_builder.with_default_menu(false);
    }
    let events = event_builder.build()?;
    #[cfg(target_os = "macos")]
    let native_events = events.create_proxy();
    #[cfg(target_os = "macos")]
    let mut native_menu = None;
    let mut recent_to_open = None;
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
    let mut print_panel = print::Panel::default();
    // The material and quality chosen last time.
    print_panel.profile = print_profile::PrintProfile::load();
    let mut outliner = outliner::Outliner::default();
    let mut show_layers = true;
    let mut show_inspector = true;
    let mut modeling = modeling::Modeling::default();
    if doc.bodies().is_empty() {
        modeling.rectangle();
    }
    // Evaluates drilled bodies with Open CASCADE and caches solid and mesh per shape.
    let kernel = cad_occt::OcctKernel::default();
    // Each shown shape's triangles and edges, kept between frames for the GPU.
    let mut display_meshes = display_mesh::DisplayMeshes::default();
    let mut cursor: Option<(f64, f64)> = None;
    let mut gesture = None;
    // Right- or middle-button drag pans; Shift-drag in Body mode draws a selection box.
    let mut panning: Option<(f64, f64)> = None;
    let mut boxing: Option<(f64, f64)> = None;
    let mut displayed = camera::Projection::default();
    let mut workspace = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.));
    let mut preview_error = None;
    // Face under the pointer, lit slightly brighter.
    let mut hovered = None;
    // Motion Studio joints and Fit Check entries, saved in the scene file. Read
    // from the document when a scene is opened, written back every frame.
    let mut study = cad_fit::Study::default();
    let mut reload_study = true;
    // A different scene was opened: forget panel positions and picks too.
    let mut new_scene = true;
    let mut animator = animation::Editor::default();
    let mut motion = motion_studio::MotionStudio::default();
    let mut fits = fit_check::FitCheckPanel::default();
    let mut enclosure_tools = enclosure::EnclosurePanel::default();
    let mut displayed_view = None;
    window.request_redraw();
    events.run(move |event, target| {
        #[cfg(target_os = "macos")]
        if matches!(event, Event::NewEvents(StartCause::Init)) {
            mac_menu::install(native_events.clone());
        }
        if let Event::UserEvent(AppEvent::Menu(tag)) = event {
            match tag {
                80 => electronics.tab = Some(board_editor::Tab::Schematic),
                81 => electronics.tab = Some(board_editor::Tab::Board),
                82 => electronics.tab = None,
                1..=3 if electronics.tab.is_some() => electronics.file_command(tag, files.path.as_deref()),
                _ if electronics.tab.is_some() => return,
                _ => {}
            }
            if matches!(tag, 80..=82) || electronics.tab.is_some() {
                window.request_redraw();
                return;
            }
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
                16 => Some(Request::OpenCura),
                17 => Some(Request::SlicePrint),
                18 => Some(Request::MotionStudio),
                19 => Some(Request::FitCheck),
                20 => Some(Request::Enclosure),
                21 => Some(Request::Animate),
                22 => Some(Request::ExportUsdz),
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
        #[cfg(target_os = "macos")]
        if matches!(event, Event::NewEvents(StartCause::Init)) {
            native_menu = recent_menu::RecentMenu::install(native_events.clone());
            if let Some(menu) = native_menu.as_mut() {
                menu.update(files.recent());
            }
        }
        #[cfg(target_os = "macos")]
        if let Event::UserEvent(AppEvent::File(action)) = event {
            use recent_menu::FileCommand;
            if !recovery.is_empty() {
                return;
            }
            let request = match action {
                FileCommand::ExportDxf => Some(Request::ExportFaceDxf),
                FileCommand::ImportDxf => Some(Request::ImportDxf),
                FileCommand::ImportKicad => Some(Request::ImportKicad),
                FileCommand::ExportKicad => Some(Request::ExportKicad),
                FileCommand::Recent(index) => {
                    recent_to_open = files.recent().get(index).cloned();
                    None
                }
                FileCommand::ClearRecent => {
                    if let Some(error) = files.clear_recent() {
                        modeling.status = Some(error);
                    }
                    None
                }
            };
            if let Some(request) = request {
                modeling.ask(request);
            }
            window.request_redraw();
            return;
        }
        let Event::WindowEvent { event, .. } = event else {
            return;
        };
        #[cfg(target_os = "macos")]
        if matches!(event, WindowEvent::Focused(true)) {
            if let Some(menu) = native_menu.as_mut() {
                menu.update(files.recent());
            }
        }
        let response = ui.on_window_event(&window, &event);
        if matches!(&event, WindowEvent::KeyboardInput { event, .. }
            if event.state == ElementState::Pressed && !event.repeat && event.logical_key == Key::Named(NamedKey::F8))
        {
            electronics.tab = if electronics.tab.is_some() { None } else { Some(board_editor::Tab::Schematic) };
            window.request_redraw();
            return;
        }
        if electronics.tab.is_some() && !matches!(event, WindowEvent::CloseRequested | WindowEvent::Resized(_) | WindowEvent::RedrawRequested) {
            if response.repaint { window.request_redraw(); }
            return;
        }
        if response.repaint {
            window.request_redraw();
        }
        if !recovery.is_empty()
            && matches!(
                event,
                WindowEvent::MouseInput { .. }
                    | WindowEvent::KeyboardInput { .. }
                    | WindowEvent::MouseWheel { .. }
                    | WindowEvent::TouchpadMagnify { .. }
            )
        {
            window.request_redraw();
            return;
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
                animator.end_drag();
                window.request_redraw();
                if modeling.dragging() {
                    modeling.cancel();
                    window.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                button: MouseButton::Right | MouseButton::Middle,
                state,
                ..
            } => {
                panning = (state == ElementState::Pressed && !response.consumed)
                    .then_some(cursor)
                    .flatten();
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                if palette.is_open() {
                    return;
                }
                if animator.open {
                    if state == ElementState::Released && animator.end_drag() {
                        window.request_redraw();
                        return;
                    }
                    if state == ElementState::Pressed && !response.consumed {
                        let hit = cursor
                            .filter(|&(x, y)| {
                                workspace.contains(egui::pos2(x as f32 / pixels, y as f32 / pixels))
                            })
                            .and_then(|point| {
                                camera::pick(&displayed, clip(point))
                                    .map(|(id, _)| (id, clip(point)))
                            });
                        if let Some((id, clip)) = hit {
                            inspector.select_body(&doc, id);
                            if animator.begin_drag(&doc, id, view, clip) {
                                gesture = None;
                                window.request_redraw();
                                return;
                            }
                        }
                    }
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
                    if let Some(point) = cursor.filter(|_| !response.consumed) {
                        let viewport = [workspace.width() * pixels, workspace.height() * pixels];
                        // Pressing a handle of the selected sketch curve drags it.
                        if mode == Mode::Sketch
                            && modeling.grab_handle(clip(point), view, &doc, viewport)
                        {
                            window.request_redraw();
                            return;
                        }
                        if matches!(mode, Mode::Body | Mode::Edge) && held.shift_key() {
                            boxing = Some(point);
                            return;
                        }
                    }
                    gesture = cursor
                        .filter(|_| !response.consumed)
                        .map(|point| (point, false));
                } else if let Some(start) = boxing.take() {
                    modeling.box_rect = None;
                    if let Some(end) = cursor {
                        let (a, b) = (clip(start), clip(end));
                        let scale = window.scale_factor();
                        let click = (end.0 - start.0).hypot(end.1 - start.1) / scale < 4.;
                        if mode == Mode::Edge {
                            // Shift-click adds or removes one edge; a box adds every
                            // visible edge whose middle is inside it.
                            if click {
                                let viewport = [workspace.width(), workspace.height()];
                                if let Some(hit) =
                                    selection::edge_at(b, view, &displayed, &doc, &kernel, viewport)
                                {
                                    inspector.toggle_edge(&doc, hit);
                                }
                            } else {
                                let hits =
                                    selection::edges_in_box(a, b, view, &displayed, &doc, &kernel);
                                inspector.add_edges(&doc, &hits);
                                modeling.status = Some(format!(
                                    "{} edges selected  ·  L to fillet them all",
                                    inspector.selected_edges().len()
                                ));
                            }
                        } else if click {
                            // Shift-click adds or removes one body.
                            if let Some((body, _)) = camera::pick(&displayed, b) {
                                inspector.toggle_body(&doc, body);
                            }
                        } else {
                            let ids = modeling::bodies_in_box(a, b, view, &doc, &kernel);
                            inspector.add_bodies(&doc, &ids);
                        }
                    }
                    window.request_redraw();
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
                if let Some(previous) = panning {
                    let (a, b) = (clip(previous), clip(new));
                    let d = view.pan_delta([b[0] - a[0], b[1] - a[1]]);
                    camera.pan[0] -= d[0];
                    camera.pan[1] -= d[1];
                    panning = Some(new);
                    cursor = Some(new);
                    window.request_redraw();
                    return;
                }
                if animator.open && animator.drag(view, clip(new)) {
                    cursor = Some(new);
                    window.request_redraw();
                    return;
                }
                if let Some(start) = boxing {
                    modeling.box_rect = Some((clip(start), clip(new)));
                    cursor = Some(new);
                    window.request_redraw();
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
                match delta {
                    // A mouse wheel zooms; two fingers on a trackpad pan.
                    MouseScrollDelta::LineDelta(_, v) => {
                        camera.zoom = (camera.zoom * (v * 0.1).exp()).clamp(0.1, 12.);
                    }
                    MouseScrollDelta::PixelDelta(p) => {
                        let (w, h) = (workspace.width() * pixels, workspace.height() * pixels);
                        let d = view.pan_delta([2. * p.x as f32 / w, -2. * p.y as f32 / h]);
                        camera.pan[0] -= d[0];
                        camera.pan[1] -= d[1];
                    }
                }
                window.request_redraw();
            }
            // Pinch to zoom on a trackpad.
            WindowEvent::TouchpadMagnify { delta, .. } if !response.consumed => {
                camera.zoom = (camera.zoom * (1. + delta as f32)).clamp(0.1, 12.);
                window.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                if !response.consumed
                    && !palette.is_open()
                    && held.alt_key()
                    && !held.super_key()
                    && !held.control_key()
                    && !held.shift_key()
                    && event.physical_key
                        == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyZ)
                {
                    display_mode = display_mode.next();
                    window.request_redraw();
                    return;
                }
                let key = match event.logical_key.as_ref() {
                    Key::Character(key) => key,
                    Key::Named(NamedKey::Escape) => "Esc",
                    Key::Named(NamedKey::Space) => " ",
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
                    if animator.open && !held.super_key() {
                        if key == " " {
                            animator.toggle_play(&doc, ctx.input(|input| input.time));
                            window.request_redraw();
                            return;
                        }
                        if key == "Esc" {
                            modeling.ask(Request::Animate);
                            window.request_redraw();
                            return;
                        }
                    }
                    // Space starts the last tool again, when no
                    // tool is running.
                    if key == " " && !held.super_key() && !modeling.active() {
                        match modeling.last_command {
                            Some(action) => {
                                execute(
                                    action,
                                    &mut modeling,
                                    &mut inspector,
                                    &mut doc,
                                    &mut camera,
                                    &kernel,
                                    &snapshot_dir,
                                );
                                modeling.status = Some(format!("Again: {}", action.title()));
                            }
                            None => {
                                modeling.status =
                                    Some("Space repeats the last tool: none used yet".into())
                            }
                        }
                        window.request_redraw();
                        return;
                    }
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
                // Switching between 3D and Electronics carries the board across:
                // in, the editor gets the scene's board; out, edits rebuild it in 3D.
                if electronics.tab.is_some() != was_electronics {
                    was_electronics = electronics.tab.is_some();
                    if was_electronics {
                        match board::scene_board(&doc) {
                            Some(scene) => {
                                electronics.pcb = scene.clone();
                                electronics_loaded = Some(scene);
                            }
                            None if electronics_loaded.is_some() => {
                                // A scene without a board: start a fresh one.
                                electronics.pcb = cad_pcb::Pcb::rectangle(70., 55.);
                                electronics_loaded = None;
                            }
                            None => {}
                        }
                    } else if electronics_loaded.as_ref() != Some(&electronics.pcb)
                        && (electronics_loaded.is_some() || !electronics.pcb.footprints.is_empty())
                    {
                        modeling.status = Some(
                            match board::update(&mut doc, &kernel, &electronics.pcb) {
                                Ok(message) => message,
                                Err(error) => format!("The board couldn't be shown in 3D: {error}"),
                            },
                        );
                        electronics_loaded = Some(electronics.pcb.clone());
                    }
                }
                if electronics.tab.is_some() && recovery.is_empty() {
                    let mut output = ctx.run(ui.take_egui_input(&window), |ctx| {
                        electronics.show(ctx, files.path.as_deref());
                    });
                    ui.handle_platform_output(&window, std::mem::take(&mut output.platform_output));
                    let result = renderer.draw(
                        &camera::Projection::default(), display_mode, ctx.screen_rect(), &ctx, output,
                    );
                    match result {
                        Ok(()) if smoke => { println!("Presented Electronics workspace"); target.exit(); }
                        Ok(()) => {}
                        Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                            renderer.resize(size.width, size.height);
                            window.request_redraw();
                        }
                        Err(wgpu::SurfaceError::Timeout) => window.request_redraw(),
                        Err(wgpu::SurfaceError::OutOfMemory) => target.exit(),
                    }
                    return;
                }
                kernel.forget_unused();
                let mut render_view = view;
                let mut selected_command = None;
                let mut recovery_choice = None;
                let mut start_slice = false;
                let mut output = ctx.run(ui.take_egui_input(&window), |ctx| {
                    if let Some(candidate) = recovery.first() {
                        workspace = ctx.screen_rect();
                        recovery_choice =
                            recovery::prompt(ctx, candidate, recovery_error.as_deref());
                        return;
                    }
                    if print_panel.open || print_panel.busy() {
                        start_slice =
                            print_panel.draw(ctx, print::body_count(&doc, &inspector.all(&doc)));
                    }
                    if animator.open && modeling.active() {
                        animator.open = false;
                        animator.stop();
                    }
                    let controls = modeling.toolbar(
                        ctx,
                        simulation.open,
                        animator.open,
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
                    if animator.open {
                        animator.timeline(ctx, &doc);
                    }
                    let studio =
                        (motion.open || fits.open || enclosure_tools.open) && !simulation.open;
                    if show_inspector
                        || simulation.open
                        || modeling.active()
                        || studio
                        || animator.open
                    {
                        egui::SidePanel::right(if simulation.open {
                            "simulation-inspector"
                        } else {
                            "model-inspector"
                        })
                        .default_width(if simulation.open || studio {
                            275.
                        } else {
                            205.
                        })
                        .width_range(185. ..=365.)
                        .resizable(true)
                        .show_separator_line(false)
                        .frame(theme::sidebar_frame(ctx))
                        .show(ctx, |ui| {
                            if !simulation.open && !animator.open {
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
                                        simulation.material = print_panel.profile.material;
                                        simulation.show(ui, &doc, inspector.selected(), &kernel);
                                    } else if animator.open {
                                        mode = Mode::Body;
                                        preview_error = None;
                                        let selected = movable(&doc, &inspector);
                                        animator.ui(ui, &mut doc, selected);
                                    } else if studio && !modeling.active() {
                                        preview_error = None;
                                        if motion.open {
                                            motion.ui(
                                                ui,
                                                &doc,
                                                &mut study,
                                                inspector.selected(),
                                                &kernel,
                                            );
                                        }
                                        if fits.open {
                                            if motion.open {
                                                ui.separator();
                                            }
                                            let face = inspector.selected_face();
                                            let profile = print_panel.profile;
                                            fits.ui(
                                                ui,
                                                &mut doc,
                                                &mut study,
                                                face,
                                                &kernel,
                                                profile.allowance(),
                                                profile.material().name,
                                            );
                                        }
                                        if enclosure_tools.open {
                                            if motion.open || fits.open {
                                                ui.separator();
                                            }
                                            let profile = print_panel.profile;
                                            enclosure_tools.ui(
                                                ui,
                                                &mut doc,
                                                inspector.selected_face(),
                                                &kernel,
                                                profile.allowance(),
                                                profile.material().name,
                                            );
                                        }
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
                    if !simulation.open && !animator.open {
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
                    simulation.heat_overlay(ctx, workspace, render_view);

                    if !palette.is_open() {
                        display_mode.toolbar(ctx, workspace);
                    }

                    let palette_was_open = palette.is_open();
                    selected_command = palette.show(ctx);
                    if palette_was_open && !palette.is_open() {
                        ctx.request_repaint();
                    }
                });
                ui.handle_platform_output(&window, std::mem::take(&mut output.platform_output));
                let recovered_or_opened = if let Some(restore) = recovery_choice {
                    let backup = recovery
                        .first()
                        .expect("recovery choice has a candidate")
                        .clone();
                    if matches!(restore, recovery::Choice::Recover) {
                        match files.recover(&mut doc, backup) {
                            Ok(()) => {
                                recovery.clear();
                                recovery_error = None;
                                true
                            }
                            Err(error) => {
                                recovery_error = Some(error);
                                false
                            }
                        }
                    } else {
                        match backup.discard() {
                            Ok(()) => {
                                recovery.remove(0);
                                recovery_error = None;
                            }
                            Err(error) => recovery_error = Some(error.to_string()),
                        }
                        false
                    }
                } else if let Some(path) = recent_to_open.take() {
                    let (opened, status) = files.open_path(&mut doc, path);
                    if status.is_some() {
                        modeling.status = status;
                    }
                    opened
                } else {
                    false
                };
                if recovered_or_opened {
                    reload_study = true;
                    new_scene = true;
                    modeling.cancel();
                    inspector.select(&doc, None);
                    camera = Camera::default();
                    outliner = outliner::Outliner::default();
                    simulation = simulation::Panel::default();
                    window.request_redraw();
                }
                if let Some(action) = selected_command {
                    if let Action::Display(mode) = action {
                        display_mode = mode;
                    } else if action == Action::CycleDisplay {
                        display_mode = display_mode.next();
                    } else {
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
                    window.request_redraw();
                }
                if start_slice {
                    if let Some(path) = files.print_path() {
                        if let Err(error) = print_panel.start(&doc, &inspector.all(&doc), path) {
                            print_panel.report(error);
                        }
                    }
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
                            // Joints and fit checks may have changed back too.
                            reload_study = true;
                            inspector.reset(&doc);
                            None
                        }
                        Request::Open => {
                            let message = files.open(&mut doc);
                            if message.is_some() {
                                reload_study = true;
                                new_scene = true;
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
                        Request::Animate => {
                            animator.open = !animator.open;
                            animator.stop();
                            modeling.cancel();
                            if animator.open {
                                simulation.open = false;
                                motion.open = false;
                                fits.open = false;
                                enclosure_tools.open = false;
                                mode = Mode::Body;
                                if let Some(id) = movable(&doc, &inspector).or_else(|| {
                                    doc.ids().find(|&id| {
                                        doc.is_body_shown(id) && !doc.is_body_locked(id)
                                    })
                                }) {
                                    inspector.select_body(&doc, id);
                                }
                            }
                            None
                        }
                        Request::Simulation => {
                            animator.open = false;
                            animator.stop();
                            modeling.cancel();
                            simulation.inlet.cancel_pick();
                            simulation.toggle();
                            motion.open = false;
                            fits.open = false;
                            enclosure_tools.open = false;
                            None
                        }
                        Request::MotionStudio | Request::FitCheck | Request::Enclosure => {
                            animator.open = false;
                            animator.stop();
                            modeling.cancel();
                            simulation.open = false;
                            let panel = match request {
                                Request::MotionStudio => &mut motion.open,
                                Request::FitCheck => &mut fits.open,
                                _ => &mut enclosure_tools.open,
                            };
                            *panel = !*panel;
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
                        Request::OpenCura => Some(
                            print_panel
                                .open_in_cura(&doc, &inspector.all(&doc), &kernel)
                                .unwrap_or_else(|error| format!("Cura handoff failed: {error}")),
                        ),
                        Request::SlicePrint => {
                            print_panel.open = true;
                            None
                        }
                        Request::ExportStep => files.export_step(&doc, &kernel),
                        Request::ExportUsdz => {
                            files.export_usdz(&doc, &kernel, &inspector.all(&doc))
                        }
                        Request::ExportFaceDxf => {
                            let (message, problems) =
                                files.export_face_dxf(&doc, &kernel, inspector.selected_face());
                            modeling.dxf_problems = problems;
                            message
                        }
                        Request::ImportStep => files.import_step(&mut doc, &kernel),
                        Request::ImportDxf => files.import_dxf(&mut doc),
                        Request::ImportKicad => files.import_kicad(&mut doc, &kernel),
                        Request::ExportKicad => files.export_kicad(&doc),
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
                #[cfg(target_os = "macos")]
                if let Some(menu) = native_menu
                    .as_mut()
                    .filter(|menu| !menu.has_paths(files.recent()))
                {
                    menu.update(files.recent());
                }
                if files.title(&doc) != title {
                    title = files.title(&doc);
                    window.set_title(&title);
                }
                if reload_study {
                    study = cad_fit::Study::decode(doc.study(), |n| doc.body_numbered(n))
                        .unwrap_or_else(|problem| {
                            modeling.status = Some(problem);
                            cad_fit::Study::default()
                        });
                    // Older files name bodies without `#`; write them the new way
                    // (not an undo step: nothing changed for the user).
                    doc.set_study(study.encode());
                    if new_scene {
                        animator.reset();
                        motion.reset();
                        fits.reset();
                        new_scene = false;
                    }
                    reload_study = false;
                }
                // Panel edits become one undo step each: wait until the mouse is
                // up and no text field has focus, so a drag isn't a hundred steps.
                let lines = study.encode();
                let settled =
                    !ctx.input(|i| i.pointer.any_down()) && ctx.memory(|m| m.focused().is_none());
                if settled && lines.as_slice() != doc.study() {
                    doc.change_study(lines);
                }
                // A new body being extruded has no id in the document yet; the
                // preview gives it the next one.
                let mut shown: Vec<(cad_model::BodyId, cad_model::Body)> = if modeling.active() {
                    modeling.preview(&doc, &kernel)
                } else if simulation.open || animator.open {
                    doc.ids().zip(doc.bodies().iter().cloned()).collect()
                } else {
                    doc.ids().zip(inspector.preview(&doc)).collect()
                };
                // Hidden bodies and layers are not drawn (a new body's preview has no
                // outliner entry yet and is always shown).
                shown.retain(|(id, _)| doc.index_of(*id).is_none() || doc.is_body_shown(*id));
                if let Some(axis) = modeling.section.filter(|_| !animator.open) {
                    shown = modeling::sectioned(shown, axis, &kernel);
                }
                let chosen =
                    if inspector.selected_edge().is_none() && inspector.selected_face().is_none() {
                        inspector.all(&doc)
                    } else {
                        Vec::new()
                    };
                let mut points = camera::project_scene_styled(
                    shown.iter().map(|(id, body)| (*id, body)),
                    &kernel,
                    &mut display_meshes,
                    |id| {
                        if animator.open {
                            animator.model_view(render_view, &doc, id)
                        } else {
                            let view = simulation.model_view(render_view, id);
                            motion.model_view(modeling.placement_view(id, view), id, &study)
                        }
                    },
                    &chosen,
                    hovered.filter(|_| {
                        mode == Mode::Face && !animator.open && !simulation.moving_preview()
                    }),
                    display_mode == DisplayMode::Clay,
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
                if !modeling.active() && !animator.open && !simulation.moving_preview() {
                    if let Some((id, face)) = inspector.selected_face() {
                        if !points.locked.contains(&id) {
                            points.highlight_face((id, face));
                        }
                    }
                    for edge in inspector.selected_edges() {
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
                points
                    .lines
                    .extend(motion.overlay_lines(render_view, &doc, &study));
                points.lines.extend(fits.overlay_lines(render_view));
                display_meshes.end_frame();
                // X-ray sorts every triangle back to front, which needs them on the CPU.
                if display_mode == DisplayMode::Xray {
                    points.move_to_cpu(|_| true);
                }
                let now = std::time::Instant::now();
                let (autosave_at, error) = if recovery.is_empty() {
                    files.autosave(&doc, now)
                } else {
                    (None, None)
                };
                if let Some(error) = error {
                    modeling.status = Some(error);
                    window.request_redraw();
                }
                let animation_at =
                    (simulation.wants_redraw() || motion.animating() || animator.animating())
                        .then(|| now + std::time::Duration::from_millis(33));
                let print_at = print_panel
                    .busy()
                    .then(|| now + std::time::Duration::from_millis(100));
                let wake = autosave_at
                    .into_iter()
                    .chain(animation_at)
                    .chain(print_at)
                    .min();
                target.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
                match renderer.draw(&points, display_mode, workspace, &ctx, output) {
                    Ok(()) if smoke => {
                        println!(
                            "Presented {} triangles from {} bodies",
                            points.triangle_count(),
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
    if action.repeatable() {
        modeling.last_command = Some(action);
    }
    match action {
        Action::Request(request) => modeling.ask(request),
        Action::Display(_) | Action::CycleDisplay => {} // Handled by the viewport event loop.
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
            let edges = inspector.selected_edges();
            inspector.select(doc, None);
            if action == Action::Fillet {
                modeling.fillet();
            } else {
                modeling.chamfer();
            }
            modeling.use_selected_edges(doc, kernel, &edges);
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
        Action::ViewTop => set_view(camera, 0., std::f32::consts::FRAC_PI_2),
        Action::ViewFront => set_view(camera, 0., 0.),
        Action::ViewRight => set_view(camera, -std::f32::consts::FRAC_PI_2, 0.),
        Action::ViewIso => set_view(camera, -std::f32::consts::FRAC_PI_4, 0.6155),
        Action::Perspective => {
            camera.perspective = !camera.perspective;
            modeling.status = Some(
                if camera.perspective {
                    "Perspective view"
                } else {
                    "Flat (orthographic) view"
                }
                .into(),
            );
        }
        Action::ZoomSelection => {
            let ids = inspector.all(doc);
            let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for id in &ids {
                let (l, h) = doc.bodies()[doc.index_of(*id).unwrap()].bounds();
                for i in 0..3 {
                    low[i] = low[i].min(l[i]);
                    high[i] = high[i].max(h[i]);
                }
            }
            camera.focus = (!ids.is_empty()).then(|| {
                let centre = [0, 1, 2].map(|i| 0.5 * (low[i] + high[i]));
                let radius = (0..3).map(|i| 0.5 * (high[i] - low[i])).fold(0., f64::max);
                (centre, radius)
            });
            camera.pan = [0., 0.];
            camera.zoom = 1.;
        }
        Action::Section => {
            modeling.section = match modeling.section {
                None => Some(0),
                Some(2) => None,
                Some(axis) => Some(axis + 1),
            };
            modeling.status = Some(match modeling.section {
                Some(axis) => format!("Section view: cut across {}", ["X", "Y", "Z"][axis]),
                None => "Section view off".into(),
            });
        }
        Action::Hide | Action::Isolate | Action::ShowAll => {
            let chosen = inspector.all(doc);
            if action != Action::ShowAll && chosen.is_empty() {
                modeling.status = Some("Select bodies first (Shift-click or Shift-drag).".into());
                return;
            }
            for id in doc.ids().collect::<Vec<_>>() {
                let mut info = doc.body_info(id);
                info.visible = match action {
                    Action::Hide => info.visible && !chosen.contains(&id),
                    Action::Isolate => chosen.contains(&id),
                    _ => true,
                };
                doc.set_body_info(id, info);
            }
            if action == Action::Hide {
                inspector.select(doc, None);
            }
        }
        Action::Spline => {
            inspector.select(doc, None);
            modeling.spline();
        }
        Action::Trim => modeling.trim_tool(),
        Action::DeleteFace => {
            inspector.select(doc, None);
            modeling.face_tool(false);
        }
        Action::OffsetOutline => {
            inspector.select(doc, None);
            modeling.outline_tool();
        }
        Action::OffsetFace => {
            inspector.select(doc, None);
            modeling.face_tool(true);
        }
        Action::Corner => modeling.corner_tool(),
        Action::Split => modeling.split_tool(doc, movable(doc, inspector)),
        Action::Draft => {
            inspector.select(doc, None);
            modeling.draft_tool();
        }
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

/// Look along a preset direction, centred again.
fn set_view(camera: &mut Camera, yaw: f32, pitch: f32) {
    camera.yaw = yaw;
    camera.pitch = pitch;
    camera.pan = [0., 0.];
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
