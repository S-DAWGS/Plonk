mod align;
mod animation;
mod calm;
mod ui_shot;
mod panel_dock;
mod ar_export;
mod benchbrick_plumbing;
mod board;
mod board_editor;
mod camera;
mod commands;
mod shortcuts;
mod diagnostics;
mod display;
mod display_mesh;
mod document_save;
mod enclosure;
mod exploded;
mod engine_setting;
mod settings_panel;
mod workspace_file;
mod whats_new;
mod texture_panel;
mod files;
mod templates;
mod template_meshes;
mod template_jobs;
mod template_motion;
mod gridhaus;
mod fit_check;
mod flow;
mod history;
mod inspector;
mod inspector_groups;
#[cfg(target_os = "macos")]
mod mac_menu;
mod menu_commands;
mod mesh_import;
mod modeling;
mod battery_holder;
mod gear;
mod mold;
mod render_studio;
mod line_pass;
#[cfg_attr(not(unix), allow(dead_code))]
mod live_control;
mod sketch_solid;
mod toolbox;
mod units;
mod constraints;
mod params;
#[cfg(test)]
mod starter_templates;
mod calibration;
mod orient;
mod measured_scale;
mod overhang;
mod text;
mod motion_studio;
mod outliner;
#[cfg(test)]
mod plop_seam_tests;
#[cfg(test)]
mod test_engine;
#[cfg(test)]
mod weld_speed_tests;
#[cfg(test)]
mod perf_timing_tests;
mod part_tester;
mod print;
mod print_preview;
mod print_cost;
mod print_finish;
mod print_profile;
#[cfg(target_os = "macos")]
mod recent_menu;
mod recovery;
mod roadmap;
mod render;
mod offscreen;
mod scan;
mod schematic;
mod scratch;
mod selection;
mod shape_tools;
mod sim_job;
mod sim_setup;
mod sim_export;
mod sim_hub;
mod sim_trust;
mod simulation;
mod snapping;
mod snapshot;
mod stress;
mod theme;
mod touch;
mod thermal;
mod threads;
mod wind;
mod versions;
mod window_state;
mod workplanes;
use cad_model::{Body, BodyId, Document, Motion};
use camera::Camera;
use commands::Action;
use display::DisplayMode;
use menu_commands::{MenuCommand, MenuRoute};
use modeling::Request;
use selection::Mode;
use std::{env, fs, path::PathBuf, sync::Arc};
use diagnostics::{Diagnostics, Event as Diagnostic, Operation, Outcome};
use winit::{
    event::{ElementState, Event, MouseButton, MouseScrollDelta, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    keyboard::{Key, NamedKey},
    window::WindowBuilder,
};

/// Choices from the native Mac menu bar, delivered to the event loop.
enum AppEvent {
    #[cfg(unix)]
    Control(
        live_control::Request,
        std::sync::mpsc::SyncSender<serde_json::Value>,
        live_control::Ticket,
        live_control::Permit,
    ),
    /// A validated native menu command.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Menu(MenuCommand),
    /// File → Open Recent, Export → Face as DXF and Import DXF as Sketch.
    #[cfg(target_os = "macos")]
    File(recent_menu::FileCommand),
    #[cfg(target_os = "macos")]
    Scan(Vec<PathBuf>),
    #[cfg(target_os = "macos")]
    FinderOpen(PathBuf),
    StlLoaded(u64, mesh_import::LoadedBatch),
    TemplateReady(u64, u64, PathBuf, Result<template_meshes::PreparedScene, String>),
}

#[cfg(target_os = "macos")]
fn is_finder_scene_path(path: &std::path::Path) -> bool {
    path.is_absolute() && path.extension().and_then(std::ffi::OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("cadscene"))
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct FinderOpenQueue {
    pending: std::collections::VecDeque<PathBuf>,
}

#[cfg(target_os = "macos")]
impl FinderOpenQueue {
    fn is_current(path: &std::path::Path, current: Option<&std::path::Path>) -> bool {
        current.is_some_and(|open| open == path || fs::canonicalize(open).is_ok_and(|open| open == path))
    }

    fn enqueue(&mut self, path: PathBuf, current: Option<&std::path::Path>) -> bool {
        if !is_finder_scene_path(&path) || fs::metadata(&path).is_ok_and(|metadata| !metadata.is_file()) {
            return false;
        }
        // A moved or unreadable file still enters the normal Open path so it can report the error.
        let path = fs::canonicalize(&path).unwrap_or(path);
        if !is_finder_scene_path(&path) || Self::is_current(&path, current) || self.pending.contains(&path) {
            return false;
        }
        self.pending.push_back(path);
        true
    }

    fn take_ready(&mut self, blocked: bool) -> Option<PathBuf> {
        if blocked { None } else { self.pending.pop_front() }
    }
}

fn start_stl_import(
    paths: Vec<PathBuf>,
    doc: &cad_model::Document,
    scene: u64,
    busy: &mut bool,
    events: &winit::event_loop::EventLoopProxy<AppEvent>,
) -> String {
    if *busy {
        return "An STL import is already running.".into();
    }
    if paths.len() > mesh_import::MAX_FILES {
        return "Choose no more than 16 STL files at a time.".into();
    }
    let events = events.clone();
    let room = mesh_import::remaining(doc);
    match std::thread::Builder::new().name("stl-import".into()).spawn(move || {
        let result = std::panic::catch_unwind(|| mesh_import::load(paths, room))
            .unwrap_or_else(|_| mesh_import::LoadedBatch::failed("The STL import stopped unexpectedly. Try again with a different STL."));
        let _ = events.send_event(AppEvent::StlLoaded(scene, result));
    }) {
        Ok(_) => {
            *busy = true;
            "Importing STL…".into()
        }
        Err(error) => format!("Couldn't start STL import: {error}"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if env::args_os().nth(1).is_some_and(|a| a == "--render") {
        return offscreen::run_cli().map_err(Into::into);
    }
    ui_shot::start();
    recovery::carry_over_old_data();
    let mut args = env::args_os().skip(1).peekable();
    let smoke = args.peek().is_some_and(|arg| arg == "--smoke");
    if smoke {
        args.next();
    }
    let mut opened = args.next().map(PathBuf::from);
    let mut electronics = board_editor::Workspace::default();
    let mut was_electronics = false;
    let opened_schematic = opened
        .as_ref()
        .and_then(|p| p.extension())
        .is_some_and(|ext| ext == "cassch");
    if opened_schematic {
        electronics.open_schematic(opened.take().unwrap());
    }
    if args.next().is_some() {
        return Err("usage: cad-view [--smoke] [SCENE|SCHEMATIC.cassch] (accepts an STL in smoke mode)".into());
    }
    let smoke_drop = if smoke && opened.as_deref().is_some_and(mesh_import::is_stl) {
        opened.take()
    } else {
        None
    };
    let diagnostics = if smoke {
        Diagnostics::default()
    } else {
        Diagnostics::new(recovery::application_data().join("diagnostics"))
    };
    electronics.use_diagnostics(diagnostics.clone());
    let (mut doc, opened) = match opened {
        Some(path) => {
            let path = document_save::destination(&path)?;
            let start = std::time::Instant::now();
            let loaded = document_save::open_scene(&path);
            diagnostics.record(Diagnostic::new(Operation::SceneOpen, if loaded.is_ok() { Outcome::Ok } else { Outcome::Error })
                .elapsed(start.elapsed()).operation_id(diagnostics.next_operation_id()));
            let (doc, revision) = loaded?;
            (doc, Some((path, revision)))
        }
        None if smoke && smoke_drop.is_none() => (cad_io::decode(cad_io::DEMO)?, None),
        None => (Document::default(), None),
    };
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
    files.use_diagnostics(diagnostics.clone());
    let schematic_note = if opened_schematic {
        None
    } else {
        electronics.use_scene_schematic(&mut doc, files.path.as_deref())
    };
    let mut recovery = files::RecoveryQueue::open(&files);
    let mut recovery_error = None;
    let mut display_mode = DisplayMode::default();
    let mut title = files.title(files.unsaved(&doc));
    // Command and Shift keys held, for shortcuts like Cmd+S.
    let mut held = winit::keyboard::ModifiersState::empty();
    let mut event_builder = EventLoopBuilder::<AppEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        event_builder.with_default_menu(false);
    }
    let events = event_builder.build()?;
    let native_events = events.create_proxy();
    #[cfg(unix)]
    let mut live_control = {
        let events = native_events.clone();
        live_control::Switch::launch(
            recovery::application_data(),
            std::env::var_os("PLONK_SOCKET").map(Into::into),
            !smoke,
            move || {
                let events = events.clone();
                Box::new(move |event| events.send_event(event).is_ok())
            },
        )
    };
    #[cfg(unix)]
    if let Some(problem) = live_control.problem() {
        eprintln!("{problem}");
    }
    #[cfg(target_os = "macos")]
    let finder_setup_error = mac_menu::install_open_documents(native_events.clone()).err();
    #[cfg(target_os = "macos")]
    let mut finder_opens = FinderOpenQueue::default();
    #[cfg(target_os = "macos")]
    let mut native_menu = None;
    let mut recent_to_open = None;
    let mut gallery = templates::Gallery::default();
    let mut template_to_open: Option<template_meshes::ReadyScene> = None;
    let mut template_ticket = 0u64;
    let mut template_meshes = template_meshes::TemplateMeshes::default();
    let mut template_motion = template_motion::Player::default();
    let mut show_template_sizes = false;
    // Where each File → Open Autosave item points, in menu order.
    #[cfg(target_os = "macos")]
    let mut autosave_paths: Vec<std::path::PathBuf> = Vec::new();
    // Open where it was last time, or big on the main screen the first time.
    let screens: Vec<window_state::Screen> = events
        .primary_monitor()
        .into_iter()
        .chain(events.available_monitors())
        .map(|m| {
            let scale = m.scale_factor();
            let at = m.position().to_logical::<f64>(scale);
            let size = m.size().to_logical::<f64>(scale);
            window_state::Screen {
                x: at.x,
                y: at.y,
                width: size.width,
                height: size.height,
            }
        })
        .collect();
    let placement = (!smoke)
        .then(|| {
            window_state::choose(
                window_state::load(&recovery::application_data()),
                &screens,
            )
        })
        .flatten();
    let mut builder = WindowBuilder::new()
        .with_title(&title)
        .with_theme(Some(winit::window::Theme::Dark))
        .with_inner_size(winit::dpi::LogicalSize::new(1000., 680.))
        .with_min_inner_size(winit::dpi::LogicalSize::new(
            window_state::MIN_SIZE[0],
            window_state::MIN_SIZE[1],
        ));
    if let Some(p) = placement {
        builder = builder
            .with_inner_size(winit::dpi::LogicalSize::new(p.width, p.height))
            .with_position(winit::dpi::LogicalPosition::new(p.x, p.y))
            .with_maximized(p.maximised);
    }
    let window = Arc::new(builder.build(&events)?);
    let mut renderer = pollster::block_on(render::Renderer::new(window.clone()))?;
    let mut camera = Camera::default();
    let mut plane_view = display::PlaneView::default();
    let mut pinned_view = display::PinnedView::default();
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
    inspector.use_saved_layout();
    let mut constraint_panel = constraints::Panel::default();
    let mut shelf = toolbox::Shelf::default();
    let mut settings_window = settings_panel::Window::default();
    let mut render_panel = render_studio::Panel::default();
    let mut shortcut_panel = shortcuts::Panel::load();
    let mut key_pending: Option<Action> = None;
    let mut threads = threads::Panel::default();
    let mut scans = scan::Scans::default();
    let mut mode = Mode::default();
    let mut palette = commands::Palette::default();
    let mut simulation = simulation::Panel::default();
    let mut plumbing = benchbrick_plumbing::Panel::default();
    let mut print_panel = print::Panel::default();
    print_panel.use_diagnostics(diagnostics.clone());
    // The material and quality chosen last time.
    print_panel.profile = print_profile::PrintProfile::load();
    print_panel.load_beds();
    print_panel.cost = print_cost::CostSettings::load();
    let mut outliner = outliner::Outliner::default();
    let mut touch_bar = touch::Bar::default();
    let mut show_roadmap = false;
    let mut whats_new = whats_new::Window::default();
    let mut texture_panel = texture_panel::Panel::default();
    whats_new.open_if_new(&recovery::application_data());
    let mut whats_new_pick: Option<commands::Action> = None;
    let mut show_layers = true;
    let mut show_inspector = true;
    // Calm mode and Simple/Full detail, saved in ui.txt.
    let mut look = calm::Ui::load(&recovery::application_data());
    // Where Layers, Inspector and Simulation sit, saved in panels.txt.
    let mut dock = panel_dock::Layout::load(&recovery::application_data());
    let mut seen_shown = [true, true];
    let mut modeling = modeling::Modeling::default();
    modeling.status = schematic_note;
    #[cfg(unix)]
    if let Some(problem) = live_control.problem() {
        modeling.status = Some(problem.into());
    }
    #[cfg(target_os = "macos")]
    if let Some(error) = finder_setup_error {
        eprintln!("{error}");
        modeling.status = Some(error.into());
    }
    if doc.bodies().is_empty() {
        modeling.rectangle();
    }
    // Evaluates bodies with Open CASCADE and caches solid and mesh per shape.
    // The engine is the one saved last time: Open CASCADE (the default) or the
    // experimental Plop. View > Geometry Engine makes a fresh kernel to switch.
    let mut kernel = engine_setting::make_kernel(engine_setting::load());
    // Each shown shape's triangles and edges, kept between frames for the GPU.
    let mut display_meshes = display_mesh::DisplayMeshes::default();
    let mut cursor: Option<(f64, f64)> = None;
    let mut drop_hover = None;
    let mut dropped: Vec<_> = smoke_drop.into_iter().collect();
    let mut scene_generation = 0u64;
    let mut stl_loading = false;
    let mut gesture = None;
    // Right- or middle-button drag pans; Shift-drag in Body mode draws a selection box.
    let mut panning: Option<(f64, f64)> = None;
    let mut boxing: Option<(f64, f64)> = None;
    let mut displayed = camera::Projection::default();
    let mut displayed_generation = None;
    let mut workspace = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.));
    let mut preview_error = None;
    // The pick under the pointer in the current selection mode.
    let mut hovered = None;
    let mut hovered_edge = None;
    let mut hover_mode = mode;
    // Motion Studio joints and Fit Check entries, saved in the scene file. Read
    // from the document when a scene is opened, written back every frame.
    let mut study = cad_fit::Study::default();
    let mut reload_study = true;
    // A different scene was opened: forget panel positions and picks too.
    let mut new_scene = true;
    let mut animator = animation::Editor::default();
    let mut exploded = exploded::Preview::default();
    let mut motion = motion_studio::MotionStudio::default();
    let mut fits = fit_check::FitCheckPanel::default();
    let mut enclosure_tools = enclosure::EnclosurePanel::default();
    let mut displayed_view = None;
    let mut checked_close = false;
    let mut frame_samples_at = std::time::Instant::now();
    let mut surface_log_at = frame_samples_at;
    let mut memory_log_at = frame_samples_at;
    window.request_redraw();
    events.run(move |event, target| {
        // Closing the window, ⌘Q and Quit from the Dock all end here: keep
        // unsaved work (saved to its file, or a backup when untitled).
        if let Event::LoopExiting = event {
            #[cfg(unix)]
            live_control.close();
            if !smoke {
                if !checked_close {
                    let board = electronics.pcb_recovery_contents();
                    electronics.sync_schematic(&mut doc);
                    let schematic = (!doc.schematic().is_empty()).then(|| doc.schematic().join("\n") + "\n");
                    let projected = electronics.sync_board(&mut doc, &kernel);
                    if projected.is_err() {
                        diagnostics.record(Diagnostic::new(Operation::ElectronicsSync, Outcome::Error));
                    }
                    let saved = files.save_on_quit(&doc);
                    let separate_board = if projected.is_err() || saved.is_err() {
                        board
                    } else {
                        None
                    };
                    let separate_schematic = if saved.is_err() { schematic } else { None };
                    electronics.preserve_on_exit(&files, separate_board, separate_schematic);
                    if saved.is_err() {
                        diagnostics.record(Diagnostic::new(Operation::Recovery, Outcome::Error));
                    }
                }
                // Remember where the window was and how big.
                let scale = window.scale_factor();
                // The content's corner, which is what the builder's position sets.
                if let Ok(at) = window.inner_position() {
                    let at = at.to_logical::<f64>(scale);
                    let size = window.inner_size().to_logical::<f64>(scale);
                    let _ = window_state::save(
                        &recovery::application_data(),
                        window_state::Placement {
                            x: at.x,
                            y: at.y,
                            width: size.width,
                            height: size.height,
                            maximised: window.is_maximized(),
                        },
                    );
                }
                diagnostics.record(Diagnostic::new(Operation::PeakMemory, Outcome::Ok));
                let _ = diagnostics.flush_for(std::time::Duration::from_millis(100));
            }
            return;
        }
        #[cfg(unix)]
        if let Event::UserEvent(AppEvent::Control(request, reply, ticket, _permit)) = event {
            // Claiming wins the race against the client's timeout, so a request
            // reported as timed out is never applied afterwards.
            if ticket.claim() {
                if request.edits_document() && (!recovery.is_empty() || electronics.tab.is_some()) {
                    let _ = reply.try_send(request.reject("finish recovery or leave Electronics before editing"));
                    return;
                }
                let (response, changed) = live_control::apply(request, &mut doc);
                if changed {
                    modeling.cancel();
                    inspector.reset(&doc);
                    reload_study = true;
                    window.request_redraw();
                }
                let _ = reply.try_send(response);
            }
            return;
        }
        #[cfg(target_os = "macos")]
        if matches!(event, Event::NewEvents(StartCause::Init)) {
            mac_menu::install();
        }
        if !smoke && matches!(event, Event::NewEvents(StartCause::Init)) {
            if let Some(folder) = files.take_electronics_recovery_notice() {
                rfd::MessageDialog::new()
                    .set_title("Electronics recovery available")
                    .set_description(format!(
                        "Plonk kept a copy of unsaved Electronics work in {}.",
                        folder.display()
                    ))
                    .show();
            }
        }
        if let Event::UserEvent(AppEvent::Menu(command)) = event {
            use MenuCommand as Menu;
            let electronics_open = electronics.tab.is_some();
            let typing =
                !electronics_open && command == Menu::SelectAll && ctx.wants_keyboard_input();
            let route = command.route(electronics_open, typing);
            match route {
                MenuRoute::Quit => {
                    if smoke || confirm_window_close(&mut files, &mut doc, &mut electronics, &kernel) {
                        checked_close = true;
                        target.exit();
                    } else {
                        window.request_redraw();
                    }
                    return;
                }
                MenuRoute::Theme => theme::colours::menu(&ctx, command.tag()),
                MenuRoute::OpenSchematic => {
                    template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                    electronics.tab = Some(board_editor::Tab::Schematic);
                }
                MenuRoute::OpenBoard => {
                    template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                    electronics.tab = Some(board_editor::Tab::Board);
                }
                MenuRoute::OpenDesign => electronics.tab = None,
                MenuRoute::Roadmap => show_roadmap = true,
                MenuRoute::WhatsNew => whats_new.open = true,
                MenuRoute::ElectronicsFile => {
                    if matches!(command, Menu::Save | Menu::SaveAs) {
                        // ⌘S saves the scene, with the board and schematic inside.
                        electronics.sync_schematic(&mut doc);
                        match electronics.sync_board(&mut doc, &kernel) {
                            Ok(_) => {
                                if let Some(status) = files.save(&doc, command == Menu::SaveAs) {
                                    outliner.refresh_versions = true;
                                    electronics.set_status(status);
                                }
                            }
                            Err(error) => electronics.set_status(format!("Couldn't save the board: {error}")),
                        }
                    } else {
                        electronics.file_command(command.tag(), files.path.as_deref());
                    }
                }
                MenuRoute::ElectronicsEdit => electronics.edit_command(command.tag()),
                MenuRoute::Ignore => return,
                MenuRoute::SelectText => {
                    // ⌘A while editing text must not select every body.
                    ui.egui_input_mut().events.push(egui::Event::Key {
                        key: egui::Key::A,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::COMMAND,
                    });
                }
                MenuRoute::Design => {}
            }
            if route != MenuRoute::Design {
                window.request_redraw();
                return;
            }
            let request = match command {
                Menu::Open => Some(Request::Open),
                Menu::Save => Some(Request::Save),
                Menu::SaveAs => Some(Request::SaveAs),
                Menu::ImportStep => Some(Request::ImportStep),
                Menu::ImportStl => Some(Request::ImportStl),
                Menu::ExportStl => Some(Request::ExportStl),
                Menu::Export3mf => Some(Request::Export3mf),
                Menu::ExportManifest => Some(Request::ExportManifest),
                Menu::ExportPartsReport => Some(Request::ExportPartsReport),
                Menu::ExportStep => Some(Request::ExportStep),
                Menu::Undo => Some(Request::Undo),
                Menu::Redo => Some(Request::Redo),
                Menu::CommandPalette => Some(Request::CommandPalette),
                Menu::OpenCura => Some(Request::OpenCura),
                Menu::SlicePrint => Some(Request::SlicePrint),
                Menu::MotionStudio => Some(Request::MotionStudio),
                Menu::FitCheck => Some(Request::FitCheck),
                Menu::Enclosure => Some(Request::Enclosure),
                Menu::Animate => Some(Request::Animate),
                Menu::ExportUsdz => Some(Request::ExportUsdz),
                Menu::Duplicate => Some(Request::Duplicate),
                Menu::SaveVersion => Some(Request::SaveVersion),
                Menu::SelectAll => Some(Request::SelectAll),
                Menu::ShowPrint => Some(Request::PrintWorkspace),
                Menu::SurfaceTexture => Some(Request::SurfaceTexture),
                _ => None,
            };
            if let Some(request) = request {
                if request == Request::Open { template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open); }
                modeling.ask(request);
            }
            match command {
                Menu::ToggleLayers => show_layers = !show_layers,
                Menu::ToggleInspector => {
                    if simulation.open {
                        simulation.toggle();
                    } else {
                        show_inspector = !show_inspector;
                    }
                }
                Menu::ToggleGrid => modeling.grid = !modeling.grid,
                Menu::ToggleSnap => modeling.snap.on = !modeling.snap.on,
                Menu::ResetView => camera = Camera::default(),
                Menu::ViewTop => set_standard_view(&mut camera, Action::ViewTop),
                Menu::ViewBottom => set_standard_view(&mut camera, Action::ViewBottom),
                Menu::ViewFront => set_standard_view(&mut camera, Action::ViewFront),
                Menu::ViewBack => set_standard_view(&mut camera, Action::ViewBack),
                Menu::ViewLeft => set_standard_view(&mut camera, Action::ViewLeft),
                Menu::ViewRight => set_standard_view(&mut camera, Action::ViewRight),
                Menu::ViewIso => set_standard_view(&mut camera, Action::ViewIso),
                Menu::Orthographic => camera.perspective = false,
                Menu::Perspective => camera.perspective = true,
                Menu::ToggleTransparency => theme::toggle_transparency(&ctx),
                Menu::CustomiseToolbar => shelf.customising = true,
                Menu::CalmMode => {
                    look.toggle_calm();
                    let _ = look.save(&recovery::application_data());
                }
                Menu::ResetPanels => {
                    dock.reset();
                    show_layers = true;
                    show_inspector = true;
                }
                Menu::DetailSimple | Menu::DetailFull => {
                    look.detail = if command == Menu::DetailSimple {
                        calm::Detail::Simple
                    } else {
                        calm::Detail::Full
                    };
                    let _ = look.save(&recovery::application_data());
                }
                Menu::Settings => settings_window.open(),
                Menu::ExportRender => render_panel.open = true,
                Menu::KeyboardShortcuts => shortcut_panel.open = true,
                Menu::EngineOcct | Menu::EnginePlop => {
                    let engine = if command == Menu::EnginePlop {
                        cad_plop::Engine::Plop
                    } else {
                        cad_plop::Engine::Occt
                    };
                    if engine_setting::choose_with_templates(
                        &mut kernel, engine, &mut template_meshes, &mut template_ticket,
                        &mut template_to_open, &mut outliner,
                    ) {
                        modeling.status = Some(match engine_setting::save(engine) {
                            Ok(()) => format!("Geometry engine: {}", engine_setting::label(engine)),
                            Err(error) => format!(
                                "Geometry engine: {} for now; couldn't save the choice: {error}",
                                engine_setting::label(engine)
                            ),
                        });
                    }
                }
                #[cfg(target_os = "macos")]
                Menu::ImportScan if recovery.is_empty() => scan::choose(&window, native_events.clone()),
                _ => {}
            }
            window.request_redraw();
            return;
        }
        #[cfg(target_os = "macos")]
        if let Event::UserEvent(AppEvent::FinderOpen(path)) = event {
            if finder_opens.enqueue(path, files.path.as_deref()) {
                template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                if electronics.tab.is_some() {
                    electronics.set_status("A Finder scene is waiting. Return to 3D Design to open it.".into());
                }
                window.request_redraw();
            }
            return;
        }
        #[cfg(target_os = "macos")]
        if let Event::UserEvent(AppEvent::Scan(paths)) = event {
            modeling.cancel();
            modeling.status = Some(scans.import_paths(&paths, &mut doc, &mut camera));
            show_inspector = true;
            window.request_redraw();
            return;
        }
        if let Event::UserEvent(AppEvent::TemplateReady(ticket, scene, path, result)) = event {
            let blocked = !recovery.is_empty() || electronics.tab.is_some()
                || electronics.pcb_recovery_contents().is_some();
            match template_meshes::check_open(ticket, scene, template_ticket, scene_generation, blocked) {
                Ok(()) => match result {
                    Ok(prepared) => {
                        template_to_open = Some(template_meshes::ReadyScene { ticket, scene, path, prepared });
                    }
                    Err(error) => modeling.status = Some(format!("Couldn't prepare template: {error}")),
                },
                Err(template_meshes::OpenRejected::Superseded) => {}
                Err(template_meshes::OpenRejected::WorkspaceChanged) => {
                    let status = "Template opening cancelled because recovery or the electronics workspace is active. Return to 3D Design and try again.".to_owned();
                    if electronics.tab.is_some() { electronics.set_status(status); }
                    else { modeling.status = Some(status); }
                }
            }
            window.request_redraw();
            return;
        }
        if let Event::UserEvent(AppEvent::StlLoaded(scene, batch)) = event {
            stl_loading = false;
            if scene != scene_generation || !recovery.is_empty() || electronics.tab.is_some() {
                let message = "Import cancelled because the active workspace changed.".to_string();
                if electronics.tab.is_some() {
                    electronics.set_status(message);
                } else {
                    modeling.status = Some(message);
                }
            } else {
                let (ids, status) = mesh_import::apply(batch, &mut doc, &mut camera);
                if let Some(&id) = ids.first() {
                    modeling.cancel();
                    inspector.select_body(&doc, id);
                    inspector.add_bodies(&doc, &ids[1..]);
                    hovered = None;
                    hovered_edge = None;
                }
                modeling.status = Some(status);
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
                autosave_paths = refresh_autosaves(menu, &files);
            }
        }
        #[cfg(target_os = "macos")]
        if let Event::UserEvent(AppEvent::File(action)) = event {
            use recent_menu::FileCommand;
            if !recovery.is_empty() {
                return;
            }
            let request = match action {
                FileCommand::NewFromTemplate => {
                    template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                    gallery.open();
                    window.request_redraw();
                    None
                }
                FileCommand::ExportDxf => Some(Request::ExportFaceDxf),
                FileCommand::ExportSketchSvg => Some(Request::ExportSketchSvg),
                FileCommand::ExportDrillTemplate
                    if electronics.tab.is_some() || print_panel.workspace => None,
                FileCommand::ExportDrillTemplate => Some(Request::ExportDrillTemplate),
                FileCommand::ExportSketchOutlineSvg => Some(Request::ExportSketchOutlineSvg),
                FileCommand::ImportDxf => Some(Request::ImportDxf),
                FileCommand::ImportCsv => Some(Request::ImportCsv),
                FileCommand::ImportSvg => Some(Request::ImportSvg),
                FileCommand::ImportKicad => Some(Request::ImportKicad),
                FileCommand::ExportKicad => Some(Request::ExportKicad),
                FileCommand::Recent(index) => {
                    if let Some(path) = files.recent().get(index).cloned() {
                        template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                        recent_to_open = Some(path);
                    }
                    None
                }
                FileCommand::Autosave(index) => {
                    if let Some(path) = autosave_paths.get(index) {
                        template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                        recovery = files::RecoveryQueue::open_at(&files, path);
                        recovery_error = None;
                        if recovery.is_empty() {
                            modeling.status = Some("That autosave is gone or open in another window.".into());
                        }
                    }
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
                autosave_paths = refresh_autosaves(menu, &files);
            }
        }
        // Native file drags report paths, not pointer coordinates. Highlight the
        // design canvas as the drop target, without stealing clicks from controls.
        match &event {
            WindowEvent::HoveredFile(path) if electronics.tab.is_none() && recovery.is_empty() => {
                drop_hover = Some(drop_hover.unwrap_or(false) || mesh_import::is_stl(path));
                window.request_redraw();
            }
            WindowEvent::HoveredFileCancelled => {
                drop_hover = None;
                window.request_redraw();
            }
            WindowEvent::DroppedFile(path) => {
                drop_hover = None;
                if electronics.tab.is_some() {
                    electronics.set_status("Switch to the 3D workspace to import STL.".into());
                } else if !recovery.is_empty() {
                    if recovery_error.is_none() {
                        recovery_error = Some("Finish or defer recovery before importing STL.".into());
                    }
                } else if dropped.len() <= mesh_import::MAX_FILES {
                    // Keep one overflow entry so a too-large batch gets a clear error.
                    dropped.push(path.clone());
                }
                window.request_redraw();
            }
            _ => {}
        }
        let response = ui.on_window_event(&window, &event);
        if matches!(&event, WindowEvent::KeyboardInput { event, .. }
            if event.state == ElementState::Pressed && !event.repeat && event.logical_key == Key::Named(NamedKey::F8))
        {
            electronics.tab = if electronics.tab.is_some() { None } else {
                template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                Some(board_editor::Tab::Schematic)
            };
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
        // A failed presentation after opening another scene can leave the old
        // pixels on screen. Do not apply pointer picks or gestures to new BodyIds
        // until a frame from this document has actually been presented. Egui has
        // already received the event, so menus and recovery controls still work.
        if !viewport_frame_current(displayed_generation, scene_generation)
            && matches!(&event, WindowEvent::MouseInput { .. } | WindowEvent::CursorMoved { .. })
        {
            if let WindowEvent::CursorMoved { position, .. } = &event {
                cursor = Some((position.x, position.y));
            }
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
            WindowEvent::CloseRequested => {
                if smoke || confirm_window_close(&mut files, &mut doc, &mut electronics, &kernel) {
                    checked_close = true;
                    target.exit();
                } else {
                    window.request_redraw();
                }
            }
            WindowEvent::Resized(s) => {
                renderer.resize(s.width, s.height);
                window.request_redraw();
            }
            WindowEvent::Focused(false) | WindowEvent::CursorLeft { .. } => {
                gesture = None;
                cursor = None;
                hovered = None;
                hovered_edge = None;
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
                if exploded.open {
                    // Identify the actual posed part without enabling normal
                    // scene picks or editing. A drag still only orbits.
                    if state == ElementState::Pressed {
                        gesture = (!response.consumed).then_some(cursor).flatten().map(|point| (point, false));
                    } else {
                        let clicked = gesture.take().is_some_and(|(_, dragged)| !dragged)
                            && !response.consumed && viewport_frame_current(displayed_generation, scene_generation);
                        if let Some(point) = cursor.filter(|&(x, y)| workspace.contains(egui::pos2(x as f32 / pixels, y as f32 / pixels))) {
                            exploded.inspect_pick(&displayed, clip(point), clicked);
                            window.request_redraw();
                        }
                    }
                    return;
                }
                if state == ElementState::Pressed
                    && !response.consumed
                    && !modeling.active()
                    && cursor.is_some_and(|(x, y)| {
                        scans.click(
                            egui::pos2(x as f32 / pixels, y as f32 / pixels),
                            workspace,
                            view,
                            &doc,
                        )
                    })
                {
                    gesture = None;
                    window.request_redraw();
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
                        if matches!(mode, Mode::Body | Mode::Edge) && (held.shift_key() || touch_bar.shift) {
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
                            let ids = modeling::bodies_in_box(a, b, &displayed, &doc);
                            inspector.add_bodies(&doc, &ids);
                        }
                    }
                    window.request_redraw();
                } else if let Some((_, false)) = gesture.take() {
                    if !response.consumed {
                        if let Some((x, y)) = cursor {
                            let pos = clip((x, y));
                            if !animator.open && !modeling.active() && !simulation.open && !print_panel.workspace
                                && matches!(mode, Mode::Body | Mode::Face) {
                                if let Some((id, _)) = camera::pick(&displayed, pos) {
                                    if template_motion.toggle(&doc, id, std::time::Instant::now()) {
                                        inspector.select_body(&doc, id);
                                        window.request_redraw();
                                        return;
                                    }
                                }
                            }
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
                let can_hover = !exploded.open
                    && !simulation.moving_preview()
                    && inside
                    && !response.consumed
                    && !orbiting
                    && !modeling.dragging();
                let under = (can_hover && matches!(mode, Mode::Face | Mode::Body))
                    .then(|| camera::pick(&displayed, clip(new)))
                    .flatten();
                let edge = (can_hover && mode == Mode::Edge && !modeling.active() && !animator.open)
                    .then(|| {
                        selection::edge_at(
                            clip(new),
                            view,
                            &displayed,
                            &doc,
                            &kernel,
                            [workspace.width(), workspace.height()],
                        )
                    })
                    .flatten();
                if under != hovered || edge != hovered_edge || mode != hover_mode {
                    hovered = under;
                    hovered_edge = edge;
                    hover_mode = mode;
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
                            if let Some(status) = plane_view.leave(&mut camera) {
                                modeling.status = Some(status.into());
                            }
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
                    && !shortcut_panel.recording()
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
                // ⌥1–9 are always the number shortcuts (modes and views), even
                // while a tool is running and plain numbers type its values.
                let alt_digit = if held.alt_key() && !held.super_key() {
                    use winit::keyboard::{KeyCode, PhysicalKey};
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Digit1) => Some("1"),
                        PhysicalKey::Code(KeyCode::Digit2) => Some("2"),
                        PhysicalKey::Code(KeyCode::Digit3) => Some("3"),
                        PhysicalKey::Code(KeyCode::Digit4) => Some("4"),
                        PhysicalKey::Code(KeyCode::Digit5) => Some("5"),
                        PhysicalKey::Code(KeyCode::Digit6) => Some("6"),
                        PhysicalKey::Code(KeyCode::Digit7) => Some("7"),
                        PhysicalKey::Code(KeyCode::Digit8) => Some("8"),
                        PhysicalKey::Code(KeyCode::Digit9) => Some("9"),
                        _ => None,
                    }
                } else {
                    None
                };
                let key = match (alt_digit, event.logical_key.as_ref()) {
                    (Some(digit), _) => digit,
                    (None, Key::Character(key)) => key,
                    (None, Key::Named(NamedKey::Escape)) => "Esc",
                    (None, Key::Named(NamedKey::Space)) => " ",
                    (None, Key::Named(NamedKey::Backspace)) => "Backspace",
                    // Other keys (Tab, Enter, arrows) are egui's: draw a frame
                    // so it sees them now, not at the next mouse move.
                    _ => {
                        window.request_redraw();
                        return;
                    }
                };
                if key == "Esc" && exploded.open && !palette.is_open() {
                    exploded = exploded::Preview::default();
                    window.request_redraw();
                    return;
                }
                if key == "Esc" {
                    scans.cancel_measure();
                }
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
                } else if !palette.is_open() && !response.consumed && !shortcut_panel.recording() {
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
                    // Backslash: calm mode, hide or show every panel.
                    if key == "\\" && !held.super_key() && !held.control_key() && !held.alt_key() {
                        look.toggle_calm();
                        let _ = look.save(&recovery::application_data());
                        window.request_redraw();
                        return;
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
                    // A number while a tool runs types its first value.
                    if alt_digit.is_none()
                        && !held.super_key()
                        && !held.control_key()
                        && modeling.start_typing(key)
                    {
                        window.request_redraw();
                        return;
                    }
                    // The user's own shortcuts come first, then the defaults.
                    let user_key = if held.alt_key() {
                        use winit::keyboard::PhysicalKey;
                        match event.physical_key {
                            PhysicalKey::Code(code) => {
                                let name = format!("{code:?}");
                                name.strip_prefix("Key")
                                    .or_else(|| name.strip_prefix("Digit"))
                                    .map(str::to_string)
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    let user_combo = shortcuts::Combo::new(
                        user_key.as_deref().unwrap_or(key),
                        held.super_key(),
                        held.shift_key(),
                        held.alt_key(),
                    );
                    if let Some(action) = shortcut_panel.map().lookup_user(&user_combo) {
                        key_pending = Some(action);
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
                            .filter(|action| !shortcut_panel.map().overridden(*action))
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
                let frame_start = std::time::Instant::now();
                // Schematic edits live in the scene, so the unsaved dot, ⌘S,
                // autosave and save on quit all include them.
                electronics.sync_schematic(&mut doc);
                if let Some(meshes) = outliner.poll_template(&mut doc) {
                    template_motion.reset();
                    template_meshes.extend(meshes);
                }
                if outliner.template_busy() {
                    window.request_redraw();
                }
                if frame_start >= memory_log_at {
                    memory_log_at = frame_start + std::time::Duration::from_secs(15);
                    diagnostics.record(Diagnostic::new(Operation::PeakMemory, Outcome::Ok));
                }
                // Commit board edits before returning to Design. If projection fails,
                // keep the edited board open instead of losing it on the next visit.
                if electronics.tab.is_some() != was_electronics {
                    if electronics.tab.is_some() {
                        template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                        electronics.use_scene_board(&doc);
                    } else {
                        match electronics.sync_board(&mut doc, &kernel) {
                            Ok(Some(status)) => modeling.status = Some(status),
                            Ok(None) => {}
                            Err(error) => {
                                electronics.set_status(format!("Couldn't update the board in 3D: {error}"));
                                electronics.tab = Some(board_editor::Tab::Board);
                            }
                        }
                    }
                    was_electronics = electronics.tab.is_some();
                }
                if electronics.tab.is_some() && recovery.is_empty() {
                    #[cfg(target_os = "macos")]
                    if let Some(menu) = native_menu.as_ref() {
                        menu.show_drill_template(false);
                    }
                    params::publish(&doc);
                    let new_title = files.title(files.unsaved(&doc));
                    if new_title != title {
                        title = new_title;
                        window.set_title(&title);
                    }
                let mut raw = ui.take_egui_input(&window);
                    let _ = ui_shot::before_frame(&mut raw);
                    let mut output = ctx.run(raw, |ctx| {
                        calm::set_detail(ctx, look.detail);
                        theme::colours::editor(ctx);
                        electronics.show(ctx, files.path.as_deref());
                        #[cfg(unix)]
                        if live_control.on()
                            && live_control::sign(ctx, ctx.available_rect().center_bottom() - egui::vec2(0., 14.))
                        {
                            live_control.set(false);
                        }
                        roadmap::show(ctx, &mut show_roadmap);
                    });
                    ui_shot::after_frame(&ctx, &output);
                    ui.handle_platform_output(&window, std::mem::take(&mut output.platform_output));
                    let repaint = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
                    if repaint.is_zero() {
                        window.request_redraw();
                    } else if let Some(wake) = std::time::Instant::now().checked_add(repaint) {
                        target.set_control_flow(ControlFlow::WaitUntil(wake));
                    }
                    let result = renderer.draw(
                        &camera::Projection::default(), display_mode, ctx.screen_rect(), &ctx, output,
                    );
                    if ui_shot::quit() {
                        target.exit();
                    }
                    observe_frame(&diagnostics, &mut frame_samples_at, &mut surface_log_at,
                        frame_start, &result, doc.bodies().len(), 0);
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
                if !dropped.is_empty() {
                    let paths = std::mem::take(&mut dropped);
                    if recovery.is_empty() && electronics.tab.is_none() {
                        modeling.status = Some(start_stl_import(
                            paths, &doc, scene_generation, &mut stl_loading, &native_events,
                        ));
                    }
                }
                kernel.forget_unused();
                let mut render_view = view;
                let command_scene_generation = scene_generation;
                let mut selected_command = None;
                let mut plane_choice = None;
                let mut pin_choice = None;
                let mut shelf_pick = None;
                let mut recovery_choice = None;
                let mut reopen_recovery = false;
                let mut start_slice = false;
                // Sizes (wall, gap…) are understood in every number box.
                params::publish(&doc);
                let displayed_autosave = files.autosave_status().clone();
                let mut raw = ui.take_egui_input(&window);
                let script_pick = ui_shot::before_frame(&mut raw);
                let mut connection = settings_panel::Connection::default();
                #[cfg(unix)]
                {
                    connection.on = live_control.on();
                    connection.from_launch = live_control.from_launch();
                    connection.path = live_control.path().display().to_string();
                    connection.problem = live_control.problem().map(str::to_owned);
                }
                let mut output = ctx.run(raw, |ctx| {
                    #[cfg(unix)]
                    if connection.on {
                        // Bottom centre, above calm mode's hint or a shelf placed there.
                        let above = if look.calm {
                            48.
                        } else if shelf.settings.place == toolbox::Place::Bottom {
                            112.
                        } else {
                            16.
                        };
                        let area = if look.calm { ctx.screen_rect() } else { workspace };
                        if live_control::sign(ctx, area.center_bottom() - egui::vec2(0., above)) {
                            connection.want = Some(false);
                        }
                    }
                    if !recovery.is_empty() {
                        workspace = ctx.screen_rect();
                        recovery_choice = recovery.prompt(ctx, recovery_error.as_deref());
                        return;
                    }
                    theme::colours::editor(ctx);
                    if let Some(message) = files.show_dxf_layer_picker(ctx, &mut doc) {
                        modeling.status = Some(message);
                    }
                    if let Some(engine) = settings_window.show(
                        ctx,
                        &mut settings_panel::Live {
                            grid: &mut modeling.grid,
                            snap: &mut modeling.snap,
                            shelf: &mut shelf.settings,
                            profile: &mut print_panel.profile,
                            cost: &mut print_panel.cost,
                            engine: kernel.engine(),
                            connection: &mut connection,
                        },
                    ) {
                        if engine_setting::choose(&mut kernel, engine) {
                            modeling.status = Some(match engine_setting::save(engine) {
                                Ok(()) => format!("Geometry engine: {}", engine_setting::label(engine)),
                                Err(error) => format!("Geometry engine: {} for now; couldn't save the choice: {error}", engine_setting::label(engine)),
                            });
                        }
                    }
                    roadmap::show(ctx, &mut show_roadmap);
                    render_panel.ui(ctx, &doc, &camera, true);
                    let chosen_bodies = inspector.all(&doc);
                    if let Some(message) = texture_panel.ui(ctx, &mut doc, &cad_plop::Shown(&kernel), &chosen_bodies, inspector.selected_face()) {
                        modeling.status = Some(message);
                    }
                    shortcut_panel.ui(ctx);
                    if let Some(action) = whats_new.ui(ctx) {
                        whats_new_pick = Some(action);
                    }
                    // Preview or Save asked for a picture: draw it with Plonk's
                    // own offscreen renderer.
                    if let Some(request) = simulation.take_png_request() {
                        let message = sim_export::run_png(&request, ctx, &doc, &camera, |job| render_studio::render(job, &kernel));
                        simulation.finish_png(message);
                    }
                    if let Some(job) = render_panel.take_job() {
                        let result = render_studio::render(&job, &kernel);
                        render_panel.finish(ctx, result);
                    }
                    if (print_panel.open && !look.calm) || print_panel.busy() {
                        start_slice =
                            print_panel.draw(ctx, &doc, &kernel, &inspector.all(&doc));
                    }
                    if animator.open && modeling.active() {
                        animator.open = false;
                        animator.stop();
                    }
                    calm::set_detail(ctx, look.detail);
                    let controls = if look.calm {
                        calm::hint(ctx);
                        Default::default()
                    } else {
                        modeling.toolbar(
                            ctx,
                            simulation.open,
                            animator.open,
                            print_panel.workspace,
                            [show_layers, show_inspector],
                            [doc.can_undo(), doc.can_redo()],
                        )
                    };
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
                    reopen_recovery = !look.calm
                        && modeling.status_bar(ctx, preview_error.as_deref(), &displayed_autosave);
                    // Before the tool panel: Enter in the Tab box applies this frame.
                    modeling.quick_box(ctx, &mut doc, &kernel, workspace);
                    if animator.open {
                        animator.timeline(ctx, &doc);
                    }
                    let studio =
                        (motion.open || fits.open || enclosure_tools.open) && !simulation.open;
                    // The 3D Print workspace has its own side panel.
                    // Turning a hidden panel on from the menu brings it back where it was.
                    if show_layers && !seen_shown[0] {
                        dock.reveal(panel_dock::Panel::Layers);
                    }
                    if show_inspector && !seen_shown[1] {
                        dock.reveal(panel_dock::Panel::Inspector);
                        dock.reveal(panel_dock::Panel::Simulation);
                    }
                    seen_shown = [show_layers, show_inspector];
                    let side_panel = if simulation.open {
                        panel_dock::Panel::Simulation
                    } else {
                        panel_dock::Panel::Inspector
                    };
                    if !print_panel.workspace
                        && !look.calm
                        && !dock.is_hidden(side_panel)
                        && (show_inspector
                            || simulation.open
                            || modeling.active()
                            || studio
                            || animator.open)
                    {
                        panel_dock::show(
                            ctx,
                            &mut dock,
                            side_panel,
                            if simulation.open || studio { 275. } else { 205. },
                            185. ..=365.,
                            theme::sidebar_frame(ctx),
                            |ui| {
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
                                        simulation.stress.set_print_profile(print_panel.profile);
                                        simulation.set_scene_name(files.scene_name());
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
                                        sketch_solid::area_readout(ui, &doc.visible_curves());
                                        preview_error = modeling.controls(ui, &mut doc, &kernel);
                                    } else {
                                        preview_error = None;
                                        ui.heading("Inspector");
                                        ui.separator();
                                        sketch_solid::area_readout(ui, &doc.visible_curves());
                                        if let Some(curve) = modeling.selected_curve {
                                            constraint_panel.ui(ui, &mut doc, &kernel, curve, modeling.paired_curve);
                                        }
                                        inspector.draw(ui, &mut doc, &kernel);
                                        if let Some(request) = inspector.take_request() { modeling.ask(request); }
                                        if inspector.take_open_sizes() { outliner.tab = outliner::Tab::Params; }
                                        if threads.show(
                                            ui,
                                            &mut doc,
                                            &kernel,
                                            inspector.selected_face(),
                                        ) {
                                            inspector.reset(&doc);
                                        }
                                        scans.inspector(ui, &mut doc, &kernel);
                                    }
                                });
                            },
                        );
                    }
                    let old_plane = doc.active_workplane().map(|p| (p.axis(), p.offset()));
                    // 3D Print keeps one slim side panel: no layers list.
                    if let Some(id) = (look.shows(show_layers) && !dock.is_hidden(panel_dock::Panel::Layers) && !print_panel.workspace)
                        .then(|| {
                            outliner.draw(ctx, &mut doc, &kernel, inspector.selected(), files.path.as_deref(), &mut dock, &template_meshes)
                        })
                        .flatten()
                    {
                        modeling.cancel();
                        inspector.select_body(&doc, id);
                    }
                    if dock.is_changed() && !ctx.input(|i| i.pointer.any_down()) {
                        let _ = dock.take_changed();
                        let _ = dock.save(&recovery::application_data());
                    }
                    if !animator.open && !modeling.active() && !simulation.open && !print_panel.workspace {
                        template_motion.ui(ctx, &doc, workspace.right_top() + egui::vec2(-155., 12.), std::time::Instant::now());
                    }
                    if let Some(path) = gallery.show(ctx) {
                        template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                        let ticket = template_ticket;
                        let scene = scene_generation;
                        let engine = kernel.engine();
                        let proxy = native_events.clone();
                        modeling.status = Some("Preparing template…".into());
                        std::thread::spawn(move || {
                            let result = template_meshes::prepare_scene(&path, engine);
                            let _ = proxy.send_event(AppEvent::TemplateReady(ticket, scene, path, result));
                        });
                    }
                    if let Some(message) = outliner.status.take() {
                        modeling.status = Some(message);
                    }
                    if std::mem::take(&mut outliner.jumped) {
                        // Like Undo: tools and picks may point at what changed.
                        modeling.cancel();
                        inspector.reset(&doc);
                        reload_study = true;
                    }
                    if let Some(version) = outliner.restore.take() {
                        template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                        let restored = restore_version_and_reset_previews(
                            &mut doc, files.path.as_deref(), &version,
                            &mut exploded, &mut animator, &mut motion, &mut fits,
                            &mut electronics,
                        );
                        if restored.is_ok() {
                            // A different scene: drop any STL import still loading for the old one.
                            advance_scene(&mut scene_generation, &mut pinned_view);
                            // Show the restored version's schematic, not the one from before.
                            electronics.use_scene_schematic(&mut doc, None);
                            outliner.version_restored();
                            reset_scene_simulations_if_replaced(true, &mut simulation, &mut template_motion, &mut template_meshes, false);
                            reset_print_scene_if_replaced(true, &mut print_panel, &mut start_slice);
                        }
                        modeling.status = Some(restored.unwrap_or_else(|error| error));
                        modeling.cancel();
                        inspector.select(&doc, None);
                        reload_study = true;
                        outliner.refresh_versions = true;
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
                    if let Some(supported) = drop_hover {
                        mesh_import::drop_hint(ctx, workspace, supported);
                    }
                    if !simulation.open && !animator.open && !print_panel.workspace && !look.calm {
                        let picked = toolbox::Picked {
                            body: inspector.selected().is_some(),
                            face: inspector.selected_face().is_some(),
                            edge: inspector.selected_edge().is_some(),
                            curve: modeling.selected_curve.is_some(),
                            round_face: matches!(
                                inspector.selected_surface(),
                                Some(cad_model::Surface::Cylinder { .. })
                            ),
                        };
                        shelf_pick = shelf.show(ctx, workspace, modeling.active_action(), picked);
                    }
                    if should_reset_exploded(
                        modeling.active() || animator.open || simulation.open,
                        print_panel.workspace,
                        print_panel.open,
                        motion.open,
                    ) {
                        exploded = exploded::Preview::default();
                    }
                    let visible = doc.ids().filter(|&id| doc.is_body_shown(id)).count();
                    if exploded.open {
                        let parts: Vec<_> = doc.ids().filter(|&id| doc.is_body_shown(id)).map(|id| (id, doc.body_info(id).name)).collect();
                        exploded.show_parts(ctx, &parts);
                    }
                    plumbing.show(ctx);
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
                    modeling.overlay(ctx, &doc, &kernel, workspace, render_view, timeline_visible);
                    simulation.heat_overlay(ctx, workspace, render_view);
                    scans.draw(ctx, workspace, render_view, &doc);

                    let (picked_view, picked_plane, picked_pin) = if palette.is_open() {
                        (None, None, None)
                    } else {
                        display_mode.toolbar(ctx, workspace);
                        if let Some(axis) = modeling
                            .section
                            .filter(|_| !animator.open && !exploded.active(visible))
                        {
                            let range = modeling::section_range(&doc, axis);
                            display::section_bar(
                                ctx,
                                workspace,
                                &mut modeling.section,
                                &mut modeling.section_at,
                                &mut modeling.section_flip,
                                range,
                            );
                        }
                        display::camera_bar(ctx, workspace, &camera, &mut plane_view, &pinned_view)
                    };
                    plane_choice = picked_plane;
                    pin_choice = picked_pin;

                    let touch_command = match touch_bar.show(ctx, workspace, modeling.active()) {
                        Some(touch::Key::Values) => {
                            modeling.open_values();
                            ctx.request_repaint();
                            None
                        }
                        Some(touch::Key::Apply) => {
                            modeling.commit(&mut doc, &kernel);
                            inspector.reset(&doc);
                            None
                        }
                        Some(touch::Key::Cancel) => {
                            modeling.cancel();
                            None
                        }
                        Some(touch::Key::Command(action)) => Some(action),
                        None => None,
                    };

                    let palette_was_open = palette.is_open();
                    palette.layouts = shelf.layout_names();
                    palette.themes = theme::custom::list_in(&theme::custom::themes_dir());
                    selected_command = palette.show(ctx).or(picked_view).or(touch_command).or(shelf_pick).or(key_pending.take()).or(whats_new_pick.take()).or(script_pick);
                    if palette_was_open && !palette.is_open() {
                        ctx.request_repaint();
                    }
                });
                ui_shot::after_frame(&ctx, &output);
                #[cfg(unix)]
                if let Some(on) = connection.want {
                    live_control.set(on);
                    window.request_redraw();
                }
                ui.handle_platform_output(&window, std::mem::take(&mut output.platform_output));
                if let Some(choice) = plane_choice {
                    let status = plane_view.apply(&mut camera, choice, || window.request_redraw());
                    modeling.status = Some(status.into());
                }
                match pin_choice {
                    Some(display::PinChoice::Pin) => {
                        pinned_view.pin(&camera, &plane_view);
                        modeling.status = Some("View pinned".into());
                        window.request_redraw();
                    }
                    Some(display::PinChoice::Recall) => {
                        if pinned_view.recall(&mut camera, &mut plane_view) {
                            modeling.status = Some("Returned to the pinned view".into());
                            window.request_redraw();
                        }
                    }
                    None => {}
                }
                // A toolbar opening action is consumed below; discard any older
                // prepared template before it gets a chance to replace the scene.
                if explicit_scene_open_pending(&modeling, selected_command) || reopen_recovery {
                    template_meshes::invalidate_open(&mut template_ticket, &mut template_to_open);
                }
                let recovered_or_opened = if let Some(choice) = recovery_choice {
                    // Recovery swaps the scene board, but leaves the separately saved schematic alone.
                    let action = if matches!(choice, recovery::Choice::Recover)
                        && electronics.pcb_recovery_contents().is_some()
                    {
                        Err("Save the current board first. Choose Later, save your changes, then open Recovery again.".into())
                    } else {
                        recovery.act(choice, &mut files, &mut doc)
                    };
                    window.request_redraw();
                    match action {
                        Ok(restored) => {
                            recovery_error = None;
                            restored
                        }
                        Err(error) => {
                            if recovery.is_empty() {
                                modeling.status = Some(error);
                                recovery_error = None;
                            } else {
                                recovery_error = Some(error);
                            }
                            false
                        }
                    }
                } else if reopen_recovery {
                    recovery = files::RecoveryQueue::open(&files);
                    recovery_error = None;
                    if recovery.is_empty() {
                        modeling.status = Some("No recovery copies are available.".into());
                    }
                    window.request_redraw();
                    false
                } else if let Some(ready) = template_to_open.take() {
                    let blocked = !recovery.is_empty() || electronics.tab.is_some()
                        || electronics.pcb_recovery_contents().is_some();
                    match ready.into_current(template_ticket, scene_generation, blocked) {
                        Ok((path, prepared, meshes)) => {
                            let (opened, status) = files.open_prepared_copy(&mut doc, &path, prepared);
                            if opened {
                                template_meshes.install(meshes);
                                show_template_sizes = true;
                            }
                            if status.is_some() { modeling.status = status; }
                            opened
                        }
                        Err(template_meshes::OpenRejected::Superseded) => false,
                        Err(template_meshes::OpenRejected::WorkspaceChanged) => {
                            let status = "Template opening cancelled because recovery or the electronics workspace is active. Return to 3D Design and try again.".to_owned();
                            if electronics.tab.is_some() { electronics.set_status(status); }
                            else { modeling.status = Some(status); }
                            false
                        }
                    }
                } else if let Some(path) = recent_to_open.take() {
                    let (opened, status) = files.open_path(&mut doc, path);
                    if status.is_some() {
                        modeling.status = status;
                    }
                    opened
                } else {
                    #[cfg(target_os = "macos")]
                    if let Some(path) = finder_opens.take_ready(!recovery.is_empty() || electronics.tab.is_some()) {
                        window.request_redraw();
                        if FinderOpenQueue::is_current(&path, files.path.as_deref()) {
                            false
                        } else if electronics.pcb_recovery_contents().is_some() {
                            modeling.status = Some("Save the current board before opening a scene from Finder.".into());
                            false
                        } else {
                            let (opened, status) = files.open_path(&mut doc, path);
                            if status.is_some() {
                                modeling.status = status;
                            }
                            opened
                        }
                    } else {
                        false
                    }
                    #[cfg(not(target_os = "macos"))]
                    false
                };
                if recovered_or_opened {
                    reset_scene_simulations_if_replaced(true, &mut simulation, &mut template_motion, &mut template_meshes, show_template_sizes);
                    reset_print_scene_if_replaced(true, &mut print_panel, &mut start_slice);
                    advance_scene(&mut scene_generation, &mut pinned_view);
                    electronics.reset_scene_board(&doc);
                                if let Some(note) = electronics.use_scene_schematic(&mut doc, files.path.as_deref()) {
                                    modeling.status = Some(note);
                                }
                    reload_study = true;
                    new_scene = true;
                    scans = scan::Scans::default();
                    modeling.cancel();
                    inspector.select(&doc, None);
                    camera = Camera::default();
                    plane_view = display::PlaneView::default();
                    outliner = outliner::Outliner::default();
                    // This path previously closed the simulation panel;
                    // keep that behavior without discarding independent pipe
                    // calculator settings or the material preference.
                    simulation.open = false;
                    window.request_redraw();
                }
                if std::mem::take(&mut show_template_sizes) {
                    outliner.tab = outliner::Tab::Params;
                    show_layers = true;
                }
                discard_queued_scene_commands(command_scene_generation != scene_generation, &mut modeling, &mut selected_command);
                if let Some(action) = selected_command {
                    if let Action::Display(mode) = action {
                        display_mode = mode;
                    } else if action == Action::CycleDisplay {
                        display_mode = display_mode.next();
                    } else if action == Action::CustomiseToolbar {
                        shelf.customising = true;
                    } else if matches!(action, Action::CalmMode | Action::DetailSimple | Action::DetailFull) {
                        match action {
                            Action::CalmMode => look.toggle_calm(),
                            Action::DetailSimple => look.detail = calm::Detail::Simple,
                            _ => look.detail = calm::Detail::Full,
                        }
                        let _ = look.save(&recovery::application_data());
                    } else if let Action::UserTheme(k) = action {
                        theme::custom::use_index(&ctx, k as usize);
                    } else if let Action::SwitchLayout(k) = action {
                        shelf.apply_layout(k as usize);
                    } else if let Action::Menu(command) = action {
                        let _ = native_events.send_event(AppEvent::Menu(command));
                    } else if action == Action::Settings {
                        settings_window.open();
                    } else if action == Action::KeyboardShortcuts {
                        shortcut_panel.open = true;
                    } else if action == Action::ExportRender {
                        render_panel.open = true;
                    } else if action == Action::Thread {
                        modeling.cancel();
                        mode = Mode::Face;
                        show_inspector = true;
                        threads.open();
                        window.request_redraw();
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
                if std::mem::take(&mut print_panel.make_kit) {
                    modeling.status = Some(
                        match calibration::add_kit(&mut doc, &kernel, cad_fit::inserts::DEFAULT) {
                            Ok(_) => "Added the printer test kit on the Test prints layer".into(),
                            Err(error) => format!("Couldn't make the test kit: {error}"),
                        },
                    );
                    window.request_redraw();
                }
                if let Some(message) = apply_queued_print_turn(&mut doc, &mut print_panel) {
                    modeling.status = Some(message);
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
                // The 3D Print workspace's export buttons.
                if let Some(request) = print_panel.request.take() {
                    modeling.ask(request);
                }
                if let Some(request) = modeling.take_request() {
                    let message = match request {
                        Request::Undo | Request::Redo => {
                            modeling.undo_or_redo(&mut doc, &kernel, request == Request::Undo);
                            // Joints and fit checks may have changed back too.
                            reload_study = true;
                            inspector.reset(&doc);
                            None
                        }
                        Request::Open => {
                            let (opened, message) = files.open(&mut doc);
                            reset_scene_simulations_if_replaced(opened, &mut simulation, &mut template_motion, &mut template_meshes, false);
                            reset_print_scene_if_replaced(opened, &mut print_panel, &mut start_slice);
                            if opened {
                                advance_scene(&mut scene_generation, &mut pinned_view);
                                electronics.reset_scene_board(&doc);
                                if let Some(note) = electronics.use_scene_schematic(&mut doc, files.path.as_deref()) {
                                    modeling.status = Some(note);
                                }
                                reload_study = true;
                                new_scene = true;
                                scans = scan::Scans::default();
                                modeling.cancel();
                                inspector.select(&doc, None);
                                camera = Camera::default();
                                plane_view = display::PlaneView::default();
                                outliner = outliner::Outliner::default();

                            }
                            message
                        }
                        Request::ClearRecentFiles => files.clear_recent(),
                        Request::NewFromTemplate => {
                            gallery.open();
                            None
                        }
                        Request::ExplodedView => {
                            modeling.cancel();
                            animator.open = false;
                            animator.stop();
                            simulation.open = false;
                            print_panel.workspace = false;
                            print_panel.open = false;
                            motion.open = false;
                            gesture = None;
                            boxing = None;
                            modeling.box_rect = None;
                            inspector.select(&doc, None);
                            hovered = None;
                            hovered_edge = None;
                            exploded.toggle();
                            window.request_redraw();
                            None
                        }
                        Request::Animate => {
                            if print_panel.workspace {
                                print_panel.workspace = false;
                                print_panel.open = false;
                            }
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
                        Request::BenchbrickPlumbing => {
                            plumbing.open = !plumbing.open;
                            None
                        }
                        Request::Simulation => {
                            if print_panel.workspace {
                                print_panel.workspace = false;
                                print_panel.open = false;
                            }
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
                            if *panel && matches!(request, Request::MotionStudio) {
                                exploded = exploded::Preview::default();
                            }
                            None
                        }
                        Request::CommandPalette => {
                            gesture = None;
                            palette.toggle();
                            None
                        }
                        Request::Save | Request::SaveAs => {
                            let message = files.save(&doc, request == Request::SaveAs);
                            outliner.refresh_versions = true;
                            message
                        }
                        Request::SaveVersion => {
                            show_layers = true;
                            outliner.start_naming();
                            None
                        }
                        Request::ExportStl => files.export_stl(&doc, &kernel),
                        Request::Export3mf => files.export_3mf(&doc, &kernel),
                        Request::ExportManifest => files.export_manifest(&doc),
                        Request::ExportPartsReport => files.export_parts_report(&doc, &kernel),
                        Request::OpenCura => Some(
                            print_panel
                                .open_in_cura(&doc, &inspector.all(&doc), &kernel)
                                .unwrap_or_else(|error| format!("Cura handoff failed: {error}")),
                        ),
                        Request::SlicePrint => {
                            print_panel.open = true;
                            exploded = exploded::Preview::default();
                            None
                        }
                        Request::SurfaceTexture => {
                            texture_panel.open = true;
                            None
                        }
                        Request::PrintWorkspace => {
                            print_panel.workspace = !print_panel.workspace;
                            print_panel.open = print_panel.workspace;
                            modeling.cancel();
                            if print_panel.workspace {
                                animator.open = false;
                                animator.stop();
                                if simulation.open {
                                    simulation.toggle();
                                }
                                motion.open = false;
                                fits.open = false;
                                enclosure_tools.open = false;
                                print_panel.step = print::Step::Prepare;
                            }
                            None
                        }
                        Request::ExportStep => files.export_step(&doc, &kernel),
                        Request::ExportUsdz => {
                            files.export_usdz(&doc, &kernel, &inspector.all(&doc))
                        }
                        Request::ExportFaceDxf | Request::ExportDrillTemplate | Request::ExportHoleCoordinatesCsv => {
                            let (format, face) = if request == Request::ExportFaceDxf {
                                (files::FaceExport::Dxf, inspector.selected_face())
                            } else if request == Request::ExportHoleCoordinatesCsv {
                                (files::FaceExport::HoleCoordinatesCsv, inspector.single_face())
                            } else {
                                (files::FaceExport::DrillTemplate, inspector.single_face())
                            };
                            let (message, problems) = files.export_face(
                                &doc, &kernel, face, format,
                            );
                            modeling.dxf_problems = problems;
                            message
                        }
                        Request::ExportSketchSvg => files.export_sketch_svg(&doc, modeling.selected_curve),
                        Request::ExportSketchOutlineSvg => {
                            files.export_sketch_outline_svg(&doc, modeling.selected_curve)
                        }
                        Request::ImportStep => files.import_step(&mut doc, &kernel),
                        Request::ImportStl if stl_loading =>
                            Some("An STL import is already running.".into()),
                        Request::ImportStl => files.choose_stl().map(|paths| start_stl_import(
                            paths, &doc, scene_generation, &mut stl_loading, &native_events,
                        )),
                        Request::ImportObj => files.import_obj(&mut doc, &mut camera),
                        Request::ImportDxf => files.import_dxf(&mut doc),
                        Request::ImportCsv => files.import_xy_csv(&mut doc),
                        Request::ImportSvg => files.import_svg(&mut doc),
                        Request::ImportKicad => files.import_kicad(&mut doc, &kernel),
                        Request::ExportKicad => files.export_kicad(&doc),
                        Request::Duplicate => {
                            Some(duplicate(&mut doc, &mut inspector, &mut modeling))
                        }
                        Request::SelectAll => Some(select_all(&doc, &mut inspector, &mut modeling)),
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
                    kernel.engine() == cad_plop::Engine::Occt,
                    kernel.engine() == cad_plop::Engine::Plop,
                ]);
                #[cfg(target_os = "macos")]
                if let Some(menu) = native_menu.as_ref() {
                    menu.show_drill_template(
                        !print_panel.workspace
                            && recovery.is_empty()
                            && inspector.single_face().is_some()
                            && inspector.selected_surface() == Some(cad_model::Surface::Plane),
                    );
                }
                #[cfg(target_os = "macos")]
                if let Some(menu) = native_menu
                    .as_mut()
                    .filter(|menu| !menu.has_paths(files.recent()))
                {
                    menu.update(files.recent());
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
                        reset_scene_previews(&mut exploded, &mut animator, &mut motion, &mut fits);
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
                let dirty = files.unsaved(&doc);
                let new_title = files.title(dirty);
                if new_title != title {
                    title = new_title;
                    window.set_title(&title);
                }
                if !viewport_frame_current(displayed_generation, scene_generation) {
                    // Reset old-document picks and gestures even when the very
                    // first new frame succeeds. A button release must never
                    // finish a gesture that started on the previous document.
                    displayed = camera::Projection::default();
                    displayed_view = None;
                    gesture = None;
                    boxing = None;
                    panning = None;
                    modeling.box_rect = None;
                    modeling.clear_placement_hover();
                    hovered = None;
                    hovered_edge = None;
                    animator.end_drag();
                }
                // A new body being extruded has no id in the document yet; the
                // preview gives it the next one.
                let (mut shown, move_mesh) = if modeling.active() {
                    // Section/assembly previews need exact placement. For a posed
                    // joint, the body must move before applying the joint transform.
                    modeling.viewport_preview(
                        &doc,
                        &kernel,
                        allow_cached_move(
                            modeling.section.is_some(),
                            print_panel.workspace,
                            exploded.open,
                            motion.open,
                        ),
                    )
                } else if simulation.open || animator.open {
                    (
                        doc.ids()
                            .zip(doc.bodies())
                            .filter(|&(id, _)| doc.is_body_shown(id))
                            .map(|(id, body)| (id, body.clone()))
                            .collect(),
                        None,
                    )
                } else {
                    (inspector.shown_preview(&doc), None)
                };
                // Hidden bodies and layers are not drawn (a new body's preview has no
                // outliner entry yet and is always shown).
                let hidden: std::collections::HashSet<_> =
                    doc.ids().filter(|&id| !doc.is_body_shown(id)).collect();
                shown.retain(|(id, _)| !hidden.contains(id));
                print_panel.check_preview(&doc, &inspector.all(&doc));
                // The toolpath preview stands in for the bodies it was sliced from.
                shown.retain(|(id, _)| !print_panel.preview.hides(*id));
                // 3D Print: the parts as they'll print (tilted); the model isn't changed.
                shown = print_panel.displayed(shown, &doc, &inspector.all(&doc));
                // Use the whole body for the balance point in section view.
                let balance_dot = inspector.balance_dot(&shown, &kernel);
                if let Some(axis) = modeling
                    .section
                    .filter(|_| !animator.open && !exploded.active(shown.len()))
                {
                    shown = modeling::sectioned(
                        shown,
                        axis,
                        modeling.section_at,
                        modeling.section_flip,
                        &kernel,
                    );
                }
                render_view = modeling.extrusion_view(render_view, &shown, &kernel);
                render_view = modeling.move_depth_view(render_view, &doc, &shown, move_mesh, &kernel);
                let was_unavailable = exploded.geometry_unavailable();
                let explosion = exploded.layout(&shown, &template_meshes.with_kernel(&kernel), &mut display_meshes);
                if was_unavailable != exploded.geometry_unavailable() {
                    window.request_redraw();
                }
                render_view = explosion.fit(render_view);
                let chosen =
                    if exploded.open {
                        exploded.inspected().into_iter().collect()
                    } else if inspector.selected_edge().is_none() && inspector.selected_face().is_none() {
                        inspector.all(&doc)
                    } else {
                        Vec::new()
                    };
                let hovered = hovered.filter(|_| !exploded.open && mode == hover_mode);
                let hovered_edge = hovered_edge.filter(|_| !exploded.open && mode == hover_mode);
                // The viewport asks Plop's engine interface for meshes.
                let mut points = camera::project_scene_styled(
                    shown.iter().map(|(id, body)| (*id, body)),
                    &cad_plop::Shown(&template_meshes.with_kernel(&kernel)),
                    &mut display_meshes,
                    |id| {
                        if exploded.open {
                            explosion.body_view(render_view, id)
                        } else if animator.open {
                            animator.model_view(render_view, &doc, id)
                        } else {
                            let view = simulation.model_view(render_view, id);
                            let view = modeling.placement_view(id, view);
                            let view = motion.model_view(
                                modeling::Modeling::move_mesh_view(id, view, move_mesh),
                                id,
                                &study,
                            );
                            if modeling.active() || simulation.open || print_panel.workspace { view }
                            else { template_motion.view(view, &doc, id, std::time::Instant::now()) }
                        }
                    },
                    &chosen,
                    hovered.filter(|_| {
                        mode == Mode::Face && !animator.open && !simulation.moving_preview()
                    }),
                    display_mode == DisplayMode::Clay,
                );
                let turn = print_panel.turn(&doc, &inspector.all(&doc));
                texture_panel.preview(&mut points, &shown, &doc, &cad_plop::Shown(&kernel), turn.as_ref());
                if gridhaus::is_gridhaus(&doc) {
                    for body in &mut points.bodies {
                        body.brass_before_y = gridhaus::brass_limit(&doc, body.id);
                    }
                }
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
                    let axis_colours = render::viewport_axis_colours(theme::colours::active());
                    points.background_grid = render_view.grid_on(bounds, axis, offset, axis_colours);
                    theme::custom::recolour_grid(&mut points.background_grid, theme::colours::active());
                }
                // Locked bodies are drawn but can't be picked.
                points.locked = doc.ids().filter(|&id| doc.is_body_locked(id)).collect();
                if !modeling.active() && !animator.open && !simulation.moving_preview() {
                    if let Some((id, face)) = inspector.selected_face() {
                        if !points.locked.contains(&id) {
                            points.highlight_face((id, face));
                        }
                    }
                    let edge_view = |id| {
                        points
                            .bodies
                            .iter()
                            .find(|b| b.id == id)
                            .map_or(render_view, |b| b.view)
                    };
                    let selected_edges = inspector.selected_edges();
                    for edge in &selected_edges {
                        points.selected_outline.extend(edge.outline(
                            &doc, &kernel, edge_view(edge.body),
                        ));
                    }
                    if let Some(edge) = hovered_edge
                        .filter(|edge| mode == Mode::Edge && !selected_edges.contains(edge))
                    {
                        points.hover_outline.extend(edge.outline(
                            &doc, &kernel, edge_view(edge.body),
                        ));
                    }
                    for body in &points.bodies {
                        if points.locked.contains(&body.id) {
                            continue;
                        }
                        if let Some(face) = body.selected_face {
                            body.mesh
                                .face_outline(body.view, face, &mut points.selected_outline);
                        }
                        if let Some((_, face)) = hovered.filter(|(id, _)| *id == body.id) {
                            match mode {
                                Mode::Face
                                    if body.hovered == Some(face) && body.selected_face != Some(face) =>
                                {
                                    body.mesh
                                        .face_outline(body.view, face, &mut points.hover_outline);
                                }
                                Mode::Body if !chosen.contains(&body.id) => {
                                    body.mesh.silhouette(body.view, &mut points.hover_outline);
                                }
                                _ => {}
                            }
                        }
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
                if let Some(dot) = balance_dot.and_then(|(id, point)| {
                    let body = points.bodies.iter().find(|body| body.id == id)?;
                    balance_dot_shape(workspace, body.view.project(point))
                }) {
                    // Keep the dot visible through the solid and behind viewport controls.
                    output.shapes.insert(0, dot);
                }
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
                points.lines.extend(print_panel.preview_lines(
                    &doc,
                    &kernel,
                    &inspector.all(&doc),
                    render_view,
                ));
                display_meshes.end_frame();
                // X-ray sorts every triangle back to front, which needs them on the CPU.
                if display_mode == DisplayMode::Xray {
                    points.move_to_cpu(|_| true);
                }
                let now = std::time::Instant::now();
                let (autosave_at, autosave_label_at) = if recovery.is_empty() {
                    let (next, _) = files.autosave(&doc, dirty, now);
                    let status = files.autosave_status();
                    if *status != displayed_autosave {
                        window.request_redraw();
                    }
                    (next, status.next_label_refresh(now))
                } else {
                    (None, None)
                };
                let animation_at =
                    (simulation.wants_redraw() || motion.animating() || animator.animating() || template_motion.animating(now))
                        .then(|| now + std::time::Duration::from_millis(16));
                let print_at = print_panel
                    .busy()
                    .then(|| now + std::time::Duration::from_millis(100));
                let wake = autosave_at
                    .into_iter()
                    .chain(autosave_label_at)
                    .chain(animation_at)
                    .chain(print_at)
                    .chain(recovery.is_empty().then(|| plumbing.next_tick()).flatten())
                    .min();
                target.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
                let frame = renderer.draw(&points, display_mode, workspace, &ctx, output);
                if ui_shot::quit() {
                    target.exit();
                }
                observe_frame(&diagnostics, &mut frame_samples_at, &mut surface_log_at,
                    frame_start, &frame, doc.bodies().len(), points.triangle_count());
                match frame {
                    Ok(()) if smoke && !stl_loading => {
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
                        displayed_generation = Some(scene_generation);
                    }
                    Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                        renderer.resize(size.width, size.height);
                        window.request_redraw();
                    }
                    Err(wgpu::SurfaceError::Timeout) => window.request_redraw(),
                    Err(wgpu::SurfaceError::OutOfMemory) => target.exit(),
                }
            }
            _ => {}
        }
    })?;
    Ok(())
}

fn observe_frame(
    diagnostics: &Diagnostics,
    frame_samples_at: &mut std::time::Instant,
    surface_log_at: &mut std::time::Instant,
    start: std::time::Instant,
    result: &Result<(), wgpu::SurfaceError>,
    bodies: usize,
    triangles: usize,
) {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let elapsed = now - start;
    let outcome = match result {
        Ok(()) => Outcome::Ok,
        Err(wgpu::SurfaceError::Lost) => Outcome::Lost,
        Err(wgpu::SurfaceError::Outdated) => Outcome::Outdated,
        Err(wgpu::SurfaceError::Timeout) => Outcome::Timeout,
        Err(wgpu::SurfaceError::OutOfMemory) => Outcome::OutOfMemory,
    };
    if result.is_ok() && now >= *frame_samples_at {
        *frame_samples_at = now + Duration::from_secs(1);
        diagnostics.record(Diagnostic::new(Operation::Frame, outcome)
            .elapsed(elapsed).bodies(bodies as u64).triangles(triangles as u64));
    } else if result.is_err() && (matches!(outcome, Outcome::OutOfMemory) || now >= *surface_log_at) {
        *surface_log_at = now + Duration::from_secs(1);
        diagnostics.record(Diagnostic::new(Operation::Surface, outcome)
            .elapsed(elapsed).bodies(bodies as u64).triangles(triangles as u64));
    }
}

fn confirm_window_close(
    files: &mut files::Files,
    doc: &mut Document,
    electronics: &mut board_editor::Workspace,
    kernel: &engine_setting::Kernel,
) -> bool {
    electronics.sync_schematic(doc);
    if let Err(error) = electronics.sync_board(doc, kernel) {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Couldn't keep the PCB changes")
            .set_description(format!("{error} The board is still open for editing."))
            .show();
        electronics.tab = Some(board_editor::Tab::Board);
        return false;
    }
    electronics.confirm_schematic_close(files.path.as_deref()) && files.confirm_close(doc)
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

fn advance_scene(generation: &mut u64, pinned_view: &mut display::PinnedView) {
    *generation = generation.wrapping_add(1);
    *pinned_view = display::PinnedView::default();
}

/// Swap the scene for a saved version, keeping what was there as a version
/// first so nothing is lost. `Ok` means the scene was replaced.
fn restore_version(
    doc: &mut cad_model::Document,
    scene: Option<&std::path::Path>,
    version: &versions::Version,
) -> Result<String, String> {
    let loaded = versions::load(&version.path)
        .map_err(|error| format!("Couldn't restore that version: {error}"))?;
    let title = if version.auto { "Saved".to_owned() } else { version.name.clone() };
    if let Some(scene) = scene {
        if let Err(error) = versions::save(scene, doc, &format!("Before restoring {title}"), false) {
            return Err(format!("Didn't restore: couldn't keep the current scene first ({error})"));
        }
    }
    *doc = loaded;
    Ok(format!(
        "Restored \"{title}\" from {}. Your previous state is kept as a version. ⌘S to keep this.",
        versions::ago(version.saved)
    ))
}

fn explicit_scene_open_pending(modeling: &modeling::Modeling, selected: Option<Action>) -> bool {
    modeling.has_scene_open_request()
        || matches!(selected, Some(Action::Request(Request::Open | Request::NewFromTemplate)))
}

/// These requests open a new scene or change UI modes without applying the
/// previous scene's geometry, selection, file path or history to the next one.
fn request_survives_scene_replacement(request: Request) -> bool {
    matches!(request, Request::Open | Request::NewFromTemplate | Request::CommandPalette
        | Request::Simulation | Request::ExplodedView | Request::BenchbrickPlumbing
        | Request::Animate | Request::PrintWorkspace | Request::MotionStudio
        | Request::FitCheck | Request::Enclosure)
}

fn action_survives_scene_replacement(action: Action) -> bool {
    match action {
        Action::Request(request) => request_survives_scene_replacement(request),
        // Display/navigation preferences and tools that start from a fresh
        // unselected state, rather than editing a body or using old picks.
        Action::Select | Action::Line | Action::Circle | Action::Arc | Action::Rectangle
        | Action::SketchRectangle | Action::Polygon | Action::Spline | Action::Measure
        | Action::ViewTop | Action::ViewBottom | Action::ViewFront | Action::ViewBack
        | Action::ViewLeft | Action::ViewRight | Action::ViewIso | Action::Perspective
        | Action::Grid | Action::Snap | Action::ResetView | Action::Display(_)
        | Action::CycleDisplay | Action::Section | Action::CustomiseToolbar
        | Action::ExportRender => true,
        _ => false,
    }
}

/// A native/toolbar/palette command can have been queued on the previous
/// scene, before a prepared template, Finder, recent file, or restored
/// version finishes replacing it in this same frame. Never apply an old
/// edit, export, save or history step to the replacement by accident.
fn discard_queued_scene_commands(replaced: bool, modeling: &mut modeling::Modeling, selected: &mut Option<Action>) {
    if !replaced {
        return;
    }
    let mut discarded = false;
    if let Some(request) = modeling.take_request() {
        if request_survives_scene_replacement(request) {
            modeling.ask(request);
        } else {
            discarded = true;
        }
    }
    if selected.is_some_and(|action| !action_survives_scene_replacement(action))
        // A retained explicit open must not be overwritten by a different
        // queued panel request when that palette action is executed below.
        || (modeling.has_scene_open_request() && matches!(selected,
            Some(Action::Request(request)) if !matches!(request, Request::Open | Request::NewFromTemplate)))
    {
        *selected = None;
        discarded = true;
    }
    if discarded {
        let notice = "Previous scene command cancelled because another scene opened.";
        match &mut modeling.status {
            Some(message) => { message.push_str("\n"); message.push_str(notice); }
            None => modeling.status = Some(notice.into()),
        }
    }
}

// Print UI is drawn before asynchronous scene replacement in a frame.
fn reset_print_scene_if_replaced(replaced: bool, panel: &mut print::Panel, start_slice: &mut bool) {
    if replaced {
        panel.reset_scene();
        // The Slice & Save intent is held separately until the UI frame
        // completes. Do not open a save dialog for the newly replaced model.
        *start_slice = false;
    }
}

fn apply_queued_print_turn(doc: &mut Document, panel: &mut print::Panel) -> Option<String> {
    let (id, motion, name) = panel.turn.take()?;
    let turned = doc.index_of(id)
        .map(|i| doc.bodies()[i].moved(&motion))
        .transpose()
        .and_then(|body| body.ok_or("The part is gone"))
        .and_then(|body| doc.modify(id, body));
    Some(match turned {
        Ok(()) => {
            doc.name_last_step(name.clone());
            name
        }
        Err(error) => format!("Couldn't turn it: {error}"),
    })
}

/// Scene-bound analysis inputs, jobs, previews and cached geometry cannot
/// follow their body IDs into a different document. A failed or cancelled
/// open keeps the active scene; the gallery can retain its freshly prepared
/// meshes, but not previews or simulations belonging to the old scene.
fn reset_scene_simulations_if_replaced(
    replaced: bool,
    simulation: &mut simulation::Panel,
    template_motion: &mut template_motion::Player,
    template_meshes: &mut template_meshes::TemplateMeshes,
    keep_prepared: bool,
) {
    if replaced {
        simulation.reset_scene();
        template_motion.reset();
        if !keep_prepared {
            template_meshes.clear();
        }
    }
}

/// Forget document-local preview poses, picks and results just as on File Open.
fn reset_scene_previews(
    exploded: &mut exploded::Preview,
    animator: &mut animation::Editor,
    motion: &mut motion_studio::MotionStudio,
    fits: &mut fit_check::FitCheckPanel,
) {
    *exploded = exploded::Preview::default();
    animator.reset();
    motion.reset();
    fits.reset();
}

/// Restore is another document replacement. A failed load must not discard
/// the previews from the scene the user is still looking at.
fn restore_version_and_reset_previews(
    doc: &mut Document,
    scene: Option<&std::path::Path>,
    version: &versions::Version,
    exploded: &mut exploded::Preview,
    animator: &mut animation::Editor,
    motion: &mut motion_studio::MotionStudio,
    fits: &mut fit_check::FitCheckPanel,
    electronics: &mut board_editor::Workspace,
) -> Result<String, String> {
    if electronics.pcb_recovery_contents().is_some() {
        return Err("Save the current board before restoring a scene version.".into());
    }
    let status = restore_version(doc, scene, version)?;
    reset_scene_previews(exploded, animator, motion, fits);
    electronics.restore_scene_board(doc);
    Ok(status)
}

/// Select every body that is shown and not locked.
fn select_all(
    doc: &cad_model::Document,
    inspector: &mut inspector::Inspector,
    modeling: &mut modeling::Modeling,
) -> String {
    modeling.cancel();
    let ids: Vec<_> = doc
        .ids()
        .filter(|&id| doc.is_body_shown(id) && !doc.is_body_locked(id))
        .collect();
    inspector.select(doc, None);
    inspector.add_bodies(doc, &ids);
    match ids.len() {
        0 => "Nothing to select".into(),
        1 => "Selected 1 body".into(),
        n => format!("Selected {n} bodies  ·  Align them in the Inspector"),
    }
}

/// Copy the selected body in place, select the copy and start moving it, so
/// it can be dragged away or placed exactly with Tab. Undo removes the copy.
fn duplicate(
    doc: &mut cad_model::Document,
    inspector: &mut inspector::Inspector,
    modeling: &mut modeling::Modeling,
) -> String {
    let Some(id) = inspector.selected().filter(|&id| doc.is_body_shown(id)) else {
        return "Select a body to duplicate it.".into();
    };
    let Some(body) = doc.index_of(id).map(|i| &doc.bodies()[i]) else {
        return "Select a body to duplicate it.".into();
    };
    if body.is_mesh() {
        if let Err(error) = doc.check_mesh_budget(body.mesh_triangle_count()) {
            return format!("Could not duplicate: {error}");
        }
    }
    let copy = doc.add_all(vec![body.clone()])[0];
    doc.copy_texture(id, copy);
    let mut info = doc.body_info(id);
    let name = info.name.clone();
    info.name = format!("{name} copy");
    info.visible = true;
    // A copy of a circuit board piece is a plain body: leaving it on the board
    // layer would make it part of the board the next time the PCB is rebuilt.
    if board::is_board_piece(doc, id) {
        info.layer = cad_model::PARTS_LAYER;
    }
    doc.set_body_info(copy, info);
    inspector.select_body(doc, copy);
    modeling.move_body(Some(copy));
    format!("Duplicated {name}. Drag it away, or press Tab to type how far.")
}

/// Refill File → Open Autosave; returns where each item points.
#[cfg(target_os = "macos")]
fn refresh_autosaves(menu: &mut recent_menu::RecentMenu, files: &files::Files) -> Vec<std::path::PathBuf> {
    let (paths, labels): (Vec<_>, Vec<_>) = files.autosaves().into_iter().unzip();
    menu.update_autosaves(&labels);
    paths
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

/// Run a command. A new undo step it makes is named after its message.
fn execute(
    action: Action,
    modeling: &mut modeling::Modeling,
    inspector: &mut inspector::Inspector,
    doc: &mut cad_model::Document,
    camera: &mut Camera,
    kernel: &engine_setting::Kernel,
    snapshot_dir: &std::path::Path,
) {
    let depth = doc.history_depth();
    let before = modeling.status.clone();
    execute_action(action, modeling, inspector, doc, camera, kernel, snapshot_dir);
    if doc.history_depth() > depth {
        if let Some(message) = modeling.status.as_deref().filter(|m| Some(*m) != before.as_deref()) {
            doc.name_last_step(modeling::step_name(message));
        }
    }
}

fn execute_action(
    action: Action,
    modeling: &mut modeling::Modeling,
    inspector: &mut inspector::Inspector,
    doc: &mut cad_model::Document,
    camera: &mut Camera,
    kernel: &engine_setting::Kernel,
    snapshot_dir: &std::path::Path,
) {
    if action.repeatable() {
        modeling.last_command = Some(action);
    }
    match action {
        Action::Request(request) => modeling.ask(request),
        Action::Display(_)
        | Action::CycleDisplay
        | Action::Thread
        | Action::CustomiseToolbar
        | Action::ExportRender
        | Action::CalmMode
        | Action::DetailSimple
        | Action::DetailFull
        | Action::SwitchLayout(_)
        | Action::UserTheme(_)
        | Action::Menu(_)
        | Action::Settings
        | Action::KeyboardShortcuts => {} // Handled by the viewport event loop.
        Action::Select => modeling.cancel(),
        Action::Line
        | Action::Circle
        | Action::Arc
        | Action::Extrude
        | Action::Revolve
        | Action::Loft
        | Action::Sweep
        | Action::Pipe
        | Action::DripLip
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
                Action::DripLip => modeling.profile_solid(shape_tools::ShapeKind::DripLip),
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
        Action::Pattern => modeling.pattern(doc, movable(doc, inspector), kernel),
        Action::Move => modeling.move_body(movable(doc, inspector)),
        Action::Center => {
            let selected = movable(doc, inspector);
            modeling.cancel();
            modeling.status = Some(match selected {
                Some(id) => match center_body(doc, kernel, id) {
                    Ok(()) => "Centred on the XY origin".into(),
                    Err(error) => format!("Could not centre body: {error}"),
                },
                None => "Select an unlocked body to centre it.".into(),
            });
            if let Some(id) = selected {
                inspector.select_body(doc, id);
            }
        }
        Action::Rotate => modeling.rotate_body(movable(doc, inspector)),
        Action::Combine => modeling.combine(movable(doc, inspector)),
        Action::Measure => modeling.measure_tool(),
        Action::ViewTop
        | Action::ViewBottom
        | Action::ViewFront
        | Action::ViewBack
        | Action::ViewLeft
        | Action::ViewRight
        | Action::ViewIso => {
            if let Some((yaw, pitch)) = display::angles(action) {
                set_view(camera, yaw, pitch);
            }
        }
        Action::Perspective => {
            camera.perspective = !camera.perspective;
            modeling.status = Some(display::projection_status(camera).into());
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
            modeling.section_at = None;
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
        Action::OffsetSolid => {
            let selected = inspector.all(doc);
            let one = match selected.as_slice() {
                [id] if doc.is_body_shown(*id) && !doc.is_body_locked(*id) => Some(*id),
                _ => None,
            };
            modeling.offset_solid_tool(one);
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
        Action::Split => modeling.split_tool(doc, movable(doc, inspector), kernel),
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
                modeling.paired_curve = None;
                let rules = constraints::read(doc);
                modeling.status = doc.remove_curves(&[index]).map_or_else(
                    |error| Some(error.into()),
                    |()| Some("Deleted a sketch curve".into()),
                );
                // Its constraints go too; the rest follow their curves.
                if !rules.is_empty() {
                    let kept = constraints::after_delete(&rules, index);
                    let _ = doc.change_params(constraints::lines_with(doc, &kept), Vec::new());
                }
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
        Action::TestKit => {
            modeling.status = Some(match calibration::add_kit(doc, kernel, cad_fit::inserts::DEFAULT) {
                Ok(_) => "Added the printer test kit on the Test prints layer. Print it, then pick what fitted in Slice & Export → My printer".into(),
                Err(error) => format!("Couldn't make the test kit: {error}"),
            });
        }
        Action::Text => {
            inspector.open_text();
            modeling.status = Some(if inspector.selected().is_some() {
                "Type your text in the Inspector".into()
            } else {
                "Select the part to put text on, then Add text again".into()
            });
        }
        Action::BatteryHolder => {
            inspector.open_battery_holder();
            modeling.status = Some("Set up the battery holder in the Inspector".into());
        }
        Action::Gear => {
            inspector.open_gear();
            modeling.status = Some("Set up the gear in the Inspector".into());
        }
        Action::CableClips => {
            inspector.open_cable_clips();
            modeling.status = Some("Set up cable clips in the Inspector".into());
        }
        Action::Mold => {
            inspector.open_mold();
            modeling.status = Some(if inspector.selected().is_some() {
                "Set up the mold in the Inspector".into()
            } else {
                "Select the part to mold, then Make a mold again".into()
            });
        }
        Action::SelectAll => {
            let message = select_all(doc, inspector, modeling);
            modeling.status = Some(message);
        }
        Action::Duplicate => {
            let message = duplicate(doc, inspector, modeling);
            modeling.status = Some(message);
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
fn set_standard_view(camera: &mut Camera, action: Action) {
    if let Some((yaw, pitch)) = display::angles(action) {
        set_view(camera, yaw, pitch);
    }
}

fn set_view(camera: &mut Camera, yaw: f32, pitch: f32) {
    camera.yaw = yaw;
    camera.pitch = pitch;
    camera.pan = [0., 0.];
}

fn center_body(
    doc: &mut Document,
    kernel: &engine_setting::Kernel,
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

fn should_reset_exploded(
    other_preview: bool,
    print_workspace: bool,
    print_panel: bool,
    motion: bool,
) -> bool {
    other_preview || print_workspace || print_panel || motion
}

fn viewport_frame_current(displayed: Option<u64>, scene: u64) -> bool {
    displayed == Some(scene)
}

fn allow_cached_move(section: bool, print_workspace: bool, exploded: bool, motion: bool) -> bool {
    !section && !print_workspace && !exploded && !motion
}

fn balance_dot_shape(
    workspace: egui::Rect,
    [x, y, depth]: [f32; 3],
) -> Option<egui::epaint::ClippedShape> {
    if !(-1. ..=1.).contains(&x) || !(-1. ..=1.).contains(&y) || !(0. ..=1.).contains(&depth) {
        return None;
    }
    let center = workspace.center()
        + egui::vec2(x * workspace.width() * 0.5, -y * workspace.height() * 0.5);
    Some(egui::epaint::ClippedShape {
        clip_rect: workspace,
        shape: egui::Shape::Circle(egui::epaint::CircleShape {
            center,
            radius: 5.,
            fill: egui::Color32::GOLD,
            stroke: egui::Stroke::new(1.5, egui::Color32::from_gray(30)),
        }),
    })
}

#[cfg(test)]
pub(crate) fn mesh_budget_fixture() -> Body {
    let face = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
    Body::imported_mesh(std::iter::repeat_n(face, cad_model::MAX_SCENE_MESH_TRIANGLES / 5))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balance_dot_maps_to_the_viewport_and_stays_clipped() {
        let workspace = egui::Rect::from_min_size(egui::pos2(10., 20.), egui::vec2(200., 100.));
        let dot = balance_dot_shape(workspace, [0.5, 0.5, 0.4]).unwrap();
        assert_eq!(dot.clip_rect, workspace);
        let egui::Shape::Circle(circle) = dot.shape else {
            panic!("Expected a circle");
        };
        assert_eq!(circle.center, egui::pos2(160., 45.));
        assert!(balance_dot_shape(workspace, [1.5, 0., 0.4]).is_none());
        assert!(balance_dot_shape(workspace, [0., 0., -0.1]).is_none());
    }

    #[test]
    fn opening_another_scene_clears_the_pinned_view() {
        let mut generation = 0;
        let mut camera = Camera::default();
        let mut plane = display::PlaneView::default();
        let mut pinned = display::PinnedView::default();
        pinned.pin(&camera, &plane);

        advance_scene(&mut generation, &mut pinned);

        assert_eq!(generation, 1);
        camera.zoom = 2.;
        assert!(!pinned.recall(&mut camera, &mut plane));
        assert_eq!(camera.zoom, 2.);
    }

    #[test]
    fn viewport_frame_guard_rejects_reused_ids_until_new_scene_is_presented() {
        let kernel = crate::engine_setting::Kernel::default();
        let old = Document::from_bodies(vec![Body::new([0.; 3], [8.; 3]).unwrap()]);
        let new = Document::from_bodies(vec![Body::new([20., 0., 0.], [8.; 3]).unwrap()]);
        let id = old.id_at(0).unwrap();
        assert_eq!(new.id_at(0), Some(id), "scene-local IDs can be reused");
        let camera = Camera {
            pitch: std::f32::consts::FRAC_PI_2,
            yaw: 0.,
            focus: Some(([0.; 3], 50.)),
            ..Camera::default()
        };
        let view = camera::View::new(old.bodies(), &camera, 1.);
        let old_frame = camera::project_bodies(old.ids().zip(old.bodies()), &kernel, view, None);
        let new_frame = camera::project_bodies(new.ids().zip(new.bodies()), &kernel, view, None);
        let clip = |world| { let [x, y, _] = view.project(world); [x, y] };
        let old_cursor = clip([4., 4., 8.]);
        let new_cursor = clip([24., 4., 8.]);
        assert_eq!(camera::pick(&old_frame, old_cursor).map(|hit| hit.0), Some(id));
        assert!(camera::pick(&new_frame, old_cursor).is_none());
        assert!(!viewport_frame_current(None, 0));
        assert!(viewport_frame_current(Some(0), 0));
        // Scene 1 loaded, but presentation has not succeeded: the old pick is
        // valid numerically in the new document yet must not be accepted.
        assert!(!viewport_frame_current(Some(0), 1));
        assert!(viewport_frame_current(Some(1), 1));
        assert_eq!(camera::pick(&new_frame, new_cursor).map(|hit| hit.0), Some(id));
    }

    #[test]
    fn viewport_preview_guards_exploded_yields_to_standalone_print() {
        assert!(should_reset_exploded(false, false, true, false));
    }

    #[test]
    fn viewport_preview_guards_exploded_yields_to_motion_studio() {
        assert!(should_reset_exploded(false, false, false, true));
    }

    #[test]
    fn viewport_preview_guards_move_stays_exact_during_motion_studio() {
        assert!(!allow_cached_move(false, false, false, true));
    }

    #[test]
    fn viewport_preview_guards_keep_normal_and_existing_behaviour() {
        assert!(!should_reset_exploded(false, false, false, false));
        assert!(should_reset_exploded(true, false, false, false));
        assert!(should_reset_exploded(false, true, false, false));
        assert!(allow_cached_move(false, false, false, false));
        assert!(!allow_cached_move(true, false, false, false));
        assert!(!allow_cached_move(false, true, false, false));
        assert!(!allow_cached_move(false, false, true, false));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn packaged_macos_plist_registers_cadscene_as_an_editor() {
        let script = include_str!("../../../scripts/package-macos.sh");
        let (_, body) = script.split_once("<<'PLIST'\n").expect("packager's plist start");
        let (body, _) = body.split_once("\nPLIST\n").expect("packager's plist end");
        let scratch = scratch::Scratch::new(&env::temp_dir()).unwrap();
        let plist = scratch.path().join("Info.plist");
        fs::write(&plist, body).unwrap();
        let value = |key: &str| {
            let value = std::process::Command::new("/usr/libexec/PlistBuddy")
                .args(["-c", &format!("Print {key}")])
                .arg(&plist)
                .output()
                .unwrap();
            assert!(
                value.status.success(),
                "packaged plist is missing {key}: {}",
                String::from_utf8_lossy(&value.stderr),
            );
            String::from_utf8(value.stdout).unwrap().trim().to_owned()
        };
        let document_type = value(":CFBundleDocumentTypes:0:LSItemContentTypes:0");
        assert_eq!(value(":CFBundleDocumentTypes:0:CFBundleTypeRole"), "Editor");
        assert_eq!(value(":CFBundleDocumentTypes:0:LSHandlerRank"), "Default");
        assert_eq!(value(":UTExportedTypeDeclarations:0:UTTypeIdentifier"), document_type);
        assert_eq!(value(":UTExportedTypeDeclarations:0:UTTypeTagSpecification:public.filename-extension:0"), "cadscene");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finder_normalizes_and_coalesces_scene_requests() {
        use std::os::unix::fs::symlink;
        let scratch = scratch::Scratch::new(&env::temp_dir()).unwrap();
        let path = scratch.path().join("Mätte bracket #25%.CADSCENE");
        fs::write(&path, b"cadscene 18 mm\n").unwrap();
        let alias = scratch.path().join("Alias.cadscene");
        symlink(&path, &alias).unwrap();
        let canonical = fs::canonicalize(&path).unwrap();
        let mut queue = FinderOpenQueue::default();

        assert!(queue.enqueue(alias.clone(), None));
        assert!(!queue.enqueue(path.clone(), None), "pending alias and path must coalesce");
        assert_eq!(queue.take_ready(false), Some(canonical));
        assert!(!queue.enqueue(alias, Some(&path)), "already open scene must not reopen");
        assert_eq!(queue.take_ready(false), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finder_preserves_request_order_and_waits_for_recovery() {
        let scratch = scratch::Scratch::new(&env::temp_dir()).unwrap();
        let first = scratch.path().join("First.cadscene");
        let second = scratch.path().join("Second.cadscene");
        fs::write(&first, b"cadscene 18 mm\n").unwrap();
        fs::write(&second, b"cadscene 18 mm\n").unwrap();
        let mut queue = FinderOpenQueue::default();
        assert!(queue.enqueue(first.clone(), None));
        assert!(queue.enqueue(second.clone(), None));

        assert_eq!(queue.take_ready(true), None, "Finder must not interrupt the Recovery choice");
        assert_eq!(queue.take_ready(true), None);
        assert_eq!(queue.take_ready(false), Some(fs::canonicalize(first).unwrap()));
        assert_eq!(queue.take_ready(false), Some(fs::canonicalize(second).unwrap()));
        assert_eq!(queue.take_ready(false), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finder_rejects_unsupported_extensions_and_nonfiles() {
        let scratch = scratch::Scratch::new(&env::temp_dir()).unwrap();
        let mut queue = FinderOpenQueue::default();
        for filename in ["Geometry.stl", "Circuit.cassch", "No extension", "Decoy.cadscene.stl"] {
            let path = scratch.path().join(filename);
            fs::write(&path, b"cadscene 18 mm\n").unwrap();
            assert!(!queue.enqueue(path, None), "{filename} must not open as a Finder scene");
        }
        let directory = scratch.path().join("Folder.cadscene");
        fs::create_dir(&directory).unwrap();
        assert!(!queue.enqueue(directory, None));
        assert_eq!(queue.take_ready(false), None);
    }

    #[test]
    fn duplicate_copies_in_place_and_starts_moving_the_copy() {
        let mut doc = Document::from_bodies(vec![Body::new([10., -4., 7.], [12., 6., 8.]).unwrap()]);
        let id = doc.id_at(0).unwrap();
        let mut info = doc.body_info(id);
        info.name = "Bracket".into();
        doc.set_body_info(id, info);
        let mut inspector = inspector::Inspector::default();
        let mut modeling = modeling::Modeling::default();
        assert_eq!(
            duplicate(&mut doc, &mut inspector, &mut modeling),
            "Select a body to duplicate it."
        );
        inspector.select_body(&doc, id);
        let message = duplicate(&mut doc, &mut inspector, &mut modeling);
        assert!(message.starts_with("Duplicated Bracket"), "{message}");
        assert_eq!(doc.bodies().len(), 2);
        assert_eq!(doc.bodies()[0], doc.bodies()[1]);
        let copy = doc.id_at(1).unwrap();
        assert_eq!(doc.body_info(copy).name, "Bracket copy");
        assert_eq!(doc.texture(copy), None);
        assert_eq!(inspector.selected(), Some(copy));
        assert!(modeling.active());
        // One Undo takes the copy away again.
        doc.undo();
        assert_eq!(doc.bodies().len(), 1);
    }

    #[test]
    fn duplicate_keeps_the_print_texture_through_undo_and_redo() {
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [8.; 3]).unwrap()]);
        let id = doc.id_at(0).unwrap();
        doc.set_texture(id, Some(cad_model::Texture::default()));
        let mut inspector = inspector::Inspector::default();
        let mut modeling = modeling::Modeling::default();
        inspector.select_body(&doc, id);
        duplicate(&mut doc, &mut inspector, &mut modeling);
        let copy = doc.id_at(1).unwrap();
        assert_eq!(doc.texture(copy), doc.texture(id));
        assert!(doc.undo());
        assert!(doc.redo());
        assert_eq!(doc.texture(copy), doc.texture(id));
    }

    #[test]
    fn restore_version_reports_whether_the_scene_was_replaced() {
        // The event loop only cancels an in-flight STL import on `Ok`.
        let scratch = scratch::Scratch::new(&env::temp_dir()).unwrap();
        let saved = Document::from_bodies(vec![Body::new([0.; 3], [4.; 3]).unwrap()]);
        let mut bytes = Vec::new();
        cad_io::encode(&saved, &mut bytes).unwrap();
        let path = scratch.path().join("Earlier.cadscene");
        std::fs::write(&path, bytes).unwrap();
        let version = |path| versions::Version {
            path,
            name: "Earlier".into(),
            auto: false,
            saved: std::time::SystemTime::now(),
        };
        let current = Body::new([0.; 3], [2.; 3]).unwrap();

        let mut doc = Document::from_bodies(vec![current.clone()]);
        let missing = version(scratch.path().join("missing.cadscene"));
        assert!(restore_version(&mut doc, None, &missing).is_err());
        assert_eq!(doc.bodies(), [current]);

        assert!(restore_version(&mut doc, None, &version(path)).is_ok());
        assert_eq!(doc.bodies(), saved.bodies());
    }

    #[test]
    fn scene_replacement_discards_queued_old_modeling_actions_before_executing_on_new_document() {
        let scratch = scratch::Scratch::new(&env::temp_dir()).unwrap();
        let old = Document::from_bodies(vec![Body::new([0.; 3], [5.; 3]).unwrap()]);
        let new = Document::from_bodies(vec![Body::new([100., 20., 30.], [8.; 3]).unwrap()]);
        let path = scratch.path().join("New.cadscene");
        let mut bytes = Vec::new();
        cad_io::encode(&new, &mut bytes).unwrap();
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(new.id_at(0), old.id_at(0));

        let mut modeling = modeling::Modeling::default();
        // Native menu requests can be pending before redraw; the old scene's
        // palette or shelf command is resolved in the UI before the swap.
        modeling.ask(Request::ExportStl);
        let mut selected = Some(Action::AddBlock);
        let failed = document_save::open_scene(&scratch.path().join("missing.cadscene"));
        assert!(failed.is_err());
        discard_queued_scene_commands(failed.is_ok(), &mut modeling, &mut selected);
        assert_eq!(selected, Some(Action::AddBlock));
        assert_eq!(modeling.take_request(), Some(Request::ExportStl));
        modeling.ask(Request::ExportStl);

        let loaded = document_save::open_scene(&path);
        assert!(loaded.is_ok());
        // The event loop cancels the scene's tool then dispatches what the
        // old UI queued; cancel() itself does not remove a file request.
        modeling.cancel();
        discard_queued_scene_commands(loaded.is_ok(), &mut modeling, &mut selected);
        let (mut doc, _) = loaded.unwrap();
        let mut inspector = inspector::Inspector::default();
        let mut camera = Camera::default();
        let kernel = crate::engine_setting::Kernel::default();
        if let Some(action) = selected {
            execute(action, &mut modeling, &mut inspector, &mut doc, &mut camera, &kernel, scratch.path());
        }
        assert_eq!(doc.bodies(), new.bodies(), "old AddBlock command mutated the newly opened scene");
        assert_eq!(doc.history_depth(), 0);
        assert_eq!(modeling.take_request(), None, "old export was still about to run against the replacement scene");
        assert!(modeling.status.as_deref().unwrap().contains("Previous scene command cancelled"));
    }

    #[test]
    fn scene_replacement_discards_only_document_intents_and_keeps_explicit_scene_open() {
        let mut modeling = modeling::Modeling::default();
        for request in [Request::Save, Request::SaveAs, Request::SaveVersion, Request::Undo, Request::Redo,
            Request::ExportStl, Request::Export3mf, Request::ExportStep, Request::SlicePrint,
            Request::OpenCura, Request::ImportStl, Request::ImportKicad, Request::Duplicate, Request::SelectAll] {
            modeling.ask(request);
            let mut selected = None;
            discard_queued_scene_commands(true, &mut modeling, &mut selected);
            assert_eq!(modeling.take_request(), None, "old {request:?} crossed the scene replacement");
        }
        modeling.ask(Request::Simulation);
        let mut selected = Some(Action::Grid);
        discard_queued_scene_commands(true, &mut modeling, &mut selected);
        assert_eq!(modeling.take_request(), Some(Request::Simulation));
        assert_eq!(selected, Some(Action::Grid));
        modeling.ask(Request::Open);
        let mut selected = Some(Action::Request(Request::SaveAs));
        discard_queued_scene_commands(true, &mut modeling, &mut selected);
        assert_eq!(modeling.take_request(), Some(Request::Open));
        assert!(selected.is_none());
        modeling.ask(Request::Open);
        let mut selected = Some(Action::Request(Request::Simulation));
        discard_queued_scene_commands(true, &mut modeling, &mut selected);
        assert_eq!(modeling.take_request(), Some(Request::Open));
        assert!(selected.is_none(), "retained explicit Open must not be overwritten by a panel request");
        let mut selected = Some(Action::Line);
        discard_queued_scene_commands(true, &mut modeling, &mut selected);
        assert_eq!(selected, Some(Action::Line), "safe fresh tool selection survives");
        let mut selected = Some(Action::Request(Request::NewFromTemplate));
        discard_queued_scene_commands(true, &mut modeling, &mut selected);
        assert_eq!(selected, Some(Action::Request(Request::NewFromTemplate)));
    }

    #[test]
    fn explicit_palette_open_supersedes_an_older_prepared_template_before_consumption() {
        let modeling = modeling::Modeling::default();
        let mut ticket = 21;
        let mut queued = Some(template_meshes::ReadyScene {
            ticket, scene: 5, path: "older-template.cadscene".into(),
            prepared: (Document::default(), Vec::new()),
        });
        // The palette command is not yet transferred to modeling.request,
        // but is already a newer explicit choice made by the user.
        let selected = Some(Action::Request(Request::Open));
        if explicit_scene_open_pending(&modeling, selected) {
            template_meshes::invalidate_open(&mut ticket, &mut queued);
        }
        assert!(queued.is_none(), "old prepared template could consume the scene before palette Open");
        assert_ne!(ticket, 21);
        assert!(explicit_scene_open_pending(&modeling, Some(Action::Request(Request::NewFromTemplate))));
        assert!(!explicit_scene_open_pending(&modeling, Some(Action::Request(Request::Save))));
    }

    #[test]
    fn scene_replacement_resets_queued_print_intents_before_the_old_turn_can_edit_new_body() {
        let scratch = scratch::Scratch::new(&env::temp_dir()).unwrap();
        let old = Document::from_bodies(vec![Body::new([0.; 3], [5., 10., 15.]).unwrap()]);
        let saved = Document::from_bodies(vec![Body::new([100., 20., 30.], [8., 6., 4.]).unwrap()]);
        let id = old.id_at(0).unwrap();
        assert_eq!(saved.id_at(0), Some(id));
        let path = scratch.path().join("New.cadscene");
        let mut bytes = Vec::new();
        cad_io::encode(&saved, &mut bytes).unwrap();
        std::fs::write(&path, bytes).unwrap();

        let mut panel = print::Panel::default();
        // These are precisely the intents queued by the old print panel
        // before a pending successful scene replacement is consumed.
        panel.turn = Some((id, Motion::rotation(0, 90., old.bodies()[0].centre()), "Turned to print".into()));
        panel.make_kit = true;
        panel.request = Some(Request::Export3mf);
        let mut start_slice = true;

        let failed = document_save::open_scene(&scratch.path().join("missing.cadscene"));
        assert!(failed.is_err());
        reset_print_scene_if_replaced(failed.is_ok(), &mut panel, &mut start_slice);
        assert!(panel.turn.is_some() && panel.make_kit && start_slice);
        assert!(matches!(panel.request, Some(Request::Export3mf)));

        let replaced = document_save::open_scene(&path);
        assert!(replaced.is_ok());
        reset_print_scene_if_replaced(replaced.is_ok(), &mut panel, &mut start_slice);
        let (mut doc, _) = replaced.unwrap();
        assert_eq!(doc.id_at(0), Some(id));
        // Same mutation code as the event loop. Without a reset it applies
        // the old pivot and ID to the newly opened, unrelated CAD solid.
        let _ = apply_queued_print_turn(&mut doc, &mut panel);
        assert_eq!(doc.bodies(), saved.bodies(), "queued old print turn edited the new scene");
        assert_eq!(doc.history_depth(), 0);
        assert!(!panel.make_kit && !start_slice);
        assert!(panel.request.is_none());
    }

    #[test]
    fn scene_replacement_resets_reused_id_template_pose_only_after_success() {
        let scratch = scratch::Scratch::new(&env::temp_dir()).unwrap();
        let body = Body::new([0.; 3], [10.; 3]).unwrap();
        let mut old = Document::from_bodies(vec![body.clone()]);
        old.set_params(vec!["motion #0 slide 1 0 0 20".into()]);
        let mut saved = Document::from_bodies(vec![body.clone()]);
        saved.set_params(old.params().to_vec());
        let id = old.id_at(0).unwrap();
        let mut info = saved.body_info(id);
        info.name = "Different scene, same part recipe".into();
        saved.set_body_info(id, info);
        let path = scratch.path().join("New.cadscene");
        let mut bytes = Vec::new();
        cad_io::encode(&saved, &mut bytes).unwrap();
        std::fs::write(&path, bytes).unwrap();

        let mut player = template_motion::Player::default();
        let mut simulation = simulation::Panel::default();
        simulation.open = true;
        simulation.material = 1;
        let kernel = crate::engine_setting::Kernel::default();
        let exact = kernel.evaluate(&body);
        let mesh = (*exact.as_ref().as_ref().unwrap().mesh.mesh).clone();
        let mut meshes = template_meshes::TemplateMeshes::default();
        meshes.install(vec![(body.clone(), mesh.clone())]);
        let now = std::time::Instant::now();
        assert!(player.toggle(&old, id, now));
        let end = now + std::time::Duration::from_secs(2);
        let view = camera::View::new(old.bodies(), &Camera::default(), 1.);
        let centre = body.centre();
        let baseline = view.project(centre);
        let moved = player.view(view, &old, id, end).project(centre);
        assert_ne!(baseline, moved);

        let failed = document_save::open_scene(&scratch.path().join("missing.cadscene"));
        assert!(failed.is_err());
        reset_scene_simulations_if_replaced(failed.is_ok(), &mut simulation, &mut player, &mut meshes, false);
        assert_eq!(player.view(view, &old, id, end).project(centre), moved);
        assert!(meshes.cached(&body).is_some());
        assert!(simulation.open && simulation.material == 1);

        let loaded = document_save::open_scene(&path);
        assert!(loaded.is_ok());
        reset_scene_simulations_if_replaced(loaded.is_ok(), &mut simulation, &mut player, &mut meshes, false);
        let (new, _) = loaded.unwrap();
        assert_eq!(new.id_at(0), Some(id));
        assert_eq!(new.bodies(), old.bodies());
        assert_ne!(new.body_info(id).name, old.body_info(id).name);
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| player.ui(ctx, &new, egui::Pos2::ZERO, end));
        assert_eq!(player.view(view, &new, id, end).project(centre), baseline,
            "a new document must not inherit the completed template pose of old identical geometry");
        assert!(meshes.cached(&body).is_none());
        assert!(simulation.open && simulation.material == 1);

        // The gallery's verified prepared mesh is installed for the new
        // document before this reset, so preserve it only on that path.
        meshes.install(vec![(body.clone(), mesh)]);
        reset_scene_simulations_if_replaced(true, &mut simulation, &mut player, &mut meshes, true);
        assert!(meshes.cached(&body).is_some());
    }

    #[test]
    fn version_restore_clears_reused_id_animation_draft_only_on_success() {
        let scratch = scratch::Scratch::new(&env::temp_dir()).unwrap();
        let saved = Document::from_bodies(vec![Body::new([20., 0., 0.], [4.; 3]).unwrap()]);
        let mut bytes = Vec::new();
        cad_io::encode(&saved, &mut bytes).unwrap();
        let path = scratch.path().join("Earlier.cadscene");
        std::fs::write(&path, bytes).unwrap();
        let version = |path| versions::Version {
            path, name: "Earlier".into(), auto: false, saved: std::time::SystemTime::now(),
        };
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [8.; 3]).unwrap()]);
        let id = doc.id_at(0).unwrap();
        assert_eq!(saved.id_at(0), Some(id));
        let view = camera::View::new(doc.bodies(), &Camera {
            yaw: 0., pitch: std::f32::consts::FRAC_PI_2,
            focus: Some(([0.; 3], 50.)), ..Camera::default()
        }, 1.);
        let mut animator = animation::Editor::default();
        animator.open = true;
        let [x, y, _] = view.project([4., 4., 4.]);
        assert!(animator.begin_drag(&doc, id, view, [x, y]));
        assert!(animator.drag(view, [x + 0.1, y]));
        assert!(animator.end_drag());
        let point = [20., 0., 0.];
        let original = view.project(point);
        let draft = animator.model_view(view, &doc, id).project(point);
        assert_ne!(draft, original);
        // Without a scene reset, the old draft also overrides the reused ID
        // in the saved version. The geometry itself was not changed by the drag.
        assert_eq!(animator.model_view(view, &saved, id).project(point), draft);
        assert!(doc.animation().keys(id).is_empty());

        let mut exploded = exploded::Preview::default();
        exploded.toggle();
        let mut motion = motion_studio::MotionStudio::default();
        let mut fits = fit_check::FitCheckPanel::default();
        let mut electronics = board_editor::Workspace::default();
        assert!(restore_version_and_reset_previews(
            &mut doc, None, &version(scratch.path().join("missing.cadscene")),
            &mut exploded, &mut animator, &mut motion, &mut fits, &mut electronics,
        ).is_err());
        assert!(exploded.open);
        assert_eq!(animator.model_view(view, &doc, id).project(point), draft);

        assert!(restore_version_and_reset_previews(
            &mut doc, None, &version(path), &mut exploded, &mut animator, &mut motion, &mut fits, &mut electronics,
        ).is_ok());
        assert_eq!(doc.id_at(0), Some(id));
        assert_eq!(doc.bodies(), saved.bodies());
        assert!(animator.open, "reset retains the open panel just like File Open");
        assert!(!exploded.open);
        assert_eq!(animator.model_view(view, &doc, id).project(point), original);
        assert!(doc.animation().keys(id).is_empty());
    }

    #[test]
    fn duplicate_stops_at_the_mesh_scene_limit_without_changing_selection() {
        let mesh = mesh_budget_fixture();
        let mut doc = Document::from_bodies(vec![mesh; 4]);
        let mut inspector = inspector::Inspector::default();
        let mut modeling = modeling::Modeling::default();
        inspector.select_body(&doc, doc.id_at(0).unwrap());
        // A copy that uses exactly the remaining budget is fine.
        assert!(duplicate(&mut doc, &mut inspector, &mut modeling).starts_with("Duplicated"));
        let selected = inspector.selected();
        let history = doc.history_depth();
        assert!(duplicate(&mut doc, &mut inspector, &mut modeling).contains("500,000 STL triangles"));
        assert_eq!(doc.history_depth(), history);
        assert_eq!(doc.bodies().len(), 5);
        assert_eq!(inspector.selected(), selected);
    }

    #[test]
    fn center_preserves_height_and_history_by_id() {
        let original = Body::new([10., -4., 7.], [12., 6., 8.]).unwrap();
        let mut doc = Document::from_bodies(vec![original.clone()]);
        let id = doc.id_at(0).unwrap();
        let kernel = engine_setting::make_kernel(cad_plop::Engine::Occt);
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
