mod camera;
mod inspector;
mod modeling;
mod render;
mod snapshot;
use cad_model::Body;
use camera::Camera;
use std::{env, fs, sync::Arc};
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
    let scene = match args.next() {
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
    let events = EventLoop::new()?;
    let window = Arc::new(
        WindowBuilder::new()
            .with_title("casCADe")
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
        );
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
                if modeling.active() {
                    if state == ElementState::Pressed && !response.consumed {
                        gesture = None;
                        if let Some(point) = cursor {
                            // On a body: the tool acts at once (face drags need the press).
                            // On empty space: wait. A drag orbits; a click goes to the tool
                            // on release, so rectangle corners can still go anywhere.
                            if camera::pick(&displayed, clip(point)).is_some() {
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
                            let hit = camera::pick(&displayed, clip((x, y)));
                            inspector.select(&doc, hit.map(|hit| (hit, displayed.surface(hit))));
                            window.request_redraw();
                        }
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let new = (position.x, position.y);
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
            WindowEvent::MouseWheel { delta, .. } if !response.consumed => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, v) => v,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 60.,
                };
                camera.zoom = (camera.zoom * (lines * 0.1).exp()).clamp(0.1, 12.);
                window.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat && !response.consumed =>
            {
                match event.logical_key.as_ref() {
                    Key::Named(NamedKey::Escape) => modeling.cancel(),
                    Key::Character("r" | "R") => {
                        inspector.select(&doc, None);
                        modeling.rectangle();
                    }
                    Key::Character("p" | "P") => {
                        inspector.select(&doc, None);
                        modeling.pull();
                    }
                    Key::Character("h" | "H") => {
                        inspector.select(&doc, None);
                        modeling.hole();
                    }
                    Key::Character("l" | "L") => {
                        inspector.select(&doc, None);
                        modeling.fillet();
                    }
                    Key::Character("e" | "E") => {
                        let message = export_stl(&doc, &kernel, &snapshot_dir);
                        modeling.status = Some(message);
                    }
                    Key::Character("b" | "B") => {
                        let x = doc.bodies().len() as f64 * 16.;
                        if let Ok(body) = Body::new([x, 8., 5.], [12., 12., 12.]) {
                            doc.add(body);
                        }
                    }
                    Key::Named(NamedKey::Backspace) => inspector.delete(&mut doc),
                    Key::Character("z" | "Z") => {
                        modeling.cancel();
                        doc.undo();
                        inspector.reset(&doc);
                    }
                    Key::Character("y" | "Y") => {
                        modeling.cancel();
                        doc.redo();
                        inspector.reset(&doc);
                    }
                    Key::Character(key @ ("s" | "S" | "o" | "O")) => {
                        let obj = key.eq_ignore_ascii_case("o");
                        match fs::create_dir_all(&snapshot_dir)
                            .and_then(|()| snapshot::save(&doc, &kernel, obj, &snapshot_dir))
                        {
                            Ok(path) => {
                                let message = format!("Saved {}", path.display());
                                modeling.status = Some(message);
                            }
                            Err(err) => {
                                eprintln!("Save failed: {err}");
                                modeling.status = Some(format!("Save failed: {err}"));
                            }
                        }
                    }
                    Key::Character("f" | "F") => camera = Camera::default(),
                    _ => return,
                }
                window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let size = window.inner_size();
                if size.width == 0 || size.height == 0 {
                    return;
                }
                let mut render_view = view;
                let mut output = ctx.run(ui.take_egui_input(&window), |ctx| {
                    modeling.toolbar(ctx);
                    modeling.status_bar(ctx, preview_error.as_deref());
                    egui::SidePanel::right("inspector")
                        .exact_width(170.)
                        .resizable(false)
                        .show(ctx, |ui| {
                            ui.add_space(8.);
                            // Long hints and errors wrap inside the narrow panel.
                            ui.style_mut().wrap = Some(true);
                            let panel_width = ui.available_width();
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    // Without a cap the scroll area lets text run past the panel.
                                    ui.set_max_width(panel_width);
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
                    if let Some(id) = modeling.committed.take() {
                        inspector.select_body(&doc, id);
                        ctx.request_repaint();
                    }
                    workspace = ctx.available_rect();
                    render_view = camera::View::new(
                        doc.bodies(),
                        &camera,
                        workspace.width().max(1.) / workspace.height().max(1.),
                    );
                    modeling.overlay(ctx, &doc, workspace, render_view);
                });
                ui.handle_platform_output(&window, std::mem::take(&mut output.platform_output));
                if modeling.take_export() {
                    let message = export_stl(&doc, &kernel, &snapshot_dir);
                    modeling.status = Some(message);
                    window.request_redraw();
                }
                let points = camera::project_bodies(
                    doc.ids().zip(
                        if modeling.active() {
                            modeling.preview(&doc, &kernel)
                        } else {
                            inspector.preview(&doc)
                        }
                        .iter(),
                    ),
                    &kernel,
                    render_view,
                    inspector.selected(),
                );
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

/// Write a binary STL of the evaluated model, re-read it and describe the result.
fn export_stl(
    doc: &cad_model::Document,
    kernel: &cad_occt::OcctKernel,
    dir: &std::path::Path,
) -> String {
    if doc.bodies().is_empty() {
        return "Nothing to export: the model is empty.".into();
    }
    let kernel_volume: f64 = doc
        .bodies()
        .iter()
        .filter_map(|body| {
            kernel
                .evaluate(body)
                .as_ref()
                .as_ref()
                .ok()
                .map(|e| e.facts.volume)
        })
        .sum();
    match fs::create_dir_all(dir).and_then(|()| snapshot::export_stl(doc, kernel, dir)) {
        Ok((path, check)) => {
            let yes_no = |flag: bool| if flag { "yes" } else { "no" };
            let tolerance = kernel.tolerance();
            format!(
                "Exported STL: {}\nRe-read: {} triangles, bounds ({:.4}, {:.4}, {:.4}) to ({:.4}, {:.4}, {:.4}) mm, closed {}, consistently oriented {}\nSTL volume {:.6} mm³ vs kernel {:.6} mm³ (mesh error {:+.6} mm³ at {} mm / {} rad)",
                path.display(),
                check.triangles,
                check.low[0], check.low[1], check.low[2],
                check.high[0], check.high[1], check.high[2],
                yes_no(check.closed),
                yes_no(check.oriented),
                check.volume,
                kernel_volume,
                check.volume - kernel_volume,
                tolerance.linear,
                tolerance.angular,
            )
        }
        Err(error) => format!("STL export failed: {error}"),
    }
}
