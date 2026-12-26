//! Scripted screenshots for checking the UI, used only when `PLONK_UI_SCRIPT`
//! names a script file. Without it every function here does nothing.
//!
//! One step per line, run in order, a few frames apart so the UI settles:
//!
//! ```text
//! run Customise toolbar     # a ⌘K command, by its exact title
//! click Reset to default    # press the first visible text with this label
//! key Escape                # Escape, Enter, Tab or a letter
//! type dark                 # typed into whatever has the keyboard
//! wait 10                   # extra frames
//! shot toolbar-customise    # save <PLONK_UI_SHOTS>/toolbar-customise.png
//! quit
//! ```
//!
//! Lines starting with `#` and blank lines are skipped. A step that cannot
//! find its command or label is written to stderr and skipped, so one stale
//! line does not stop the rest of the script.

use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Run(String),
    Click(String),
    Key(String),
    Type(String),
    Wait(u32),
    Shot(String),
    Quit,
}

/// Frames to let the UI settle between steps (windows open, layouts finish).
const SETTLE: u32 = 4;

pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (word, rest) = line.split_once(' ').map_or((line, ""), |(w, r)| (w, r.trim()));
        let need = |what: &str| {
            if rest.is_empty() {
                Err(format!("line {}: `{word}` needs {what}", n + 1))
            } else {
                Ok(rest.to_string())
            }
        };
        steps.push(match word {
            "run" => Step::Run(need("a command title")?),
            "click" => Step::Click(need("a label")?),
            "key" => Step::Key(need("a key name")?),
            "type" => Step::Type(need("some text")?),
            "shot" => Step::Shot(need("a file name")?),
            "wait" => Step::Wait(rest.parse().map_err(|_| format!("line {}: wait needs a number", n + 1))?),
            "quit" => Step::Quit,
            other => return Err(format!("line {}: unknown step `{other}`", n + 1)),
        });
    }
    Ok(steps)
}

/// A ⌘K command by its exact title (case is ignored).
pub fn command(title: &str) -> Option<crate::commands::Action> {
    crate::commands::all()
        .into_iter()
        .find(|c| c.title.eq_ignore_ascii_case(title))
        .map(|c| c.action)
}

/// Centre of the first text in `shapes` that reads exactly `label`.
pub fn find_label(shapes: &[egui::epaint::ClippedShape], label: &str) -> Option<egui::Pos2> {
    fn walk(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.job.text.trim() == label => {
                Some(text.pos + text.galley.size() / 2.)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| walk(s, label)),
            _ => None,
        }
    }
    shapes.iter().find_map(|s| walk(&s.shape, label))
}

fn key(name: &str) -> Option<egui::Key> {
    Some(match name {
        "Escape" => egui::Key::Escape,
        "Enter" => egui::Key::Enter,
        "Tab" => egui::Key::Tab,
        other => egui::Key::from_name(other)?,
    })
}

#[derive(Default)]
struct Script {
    steps: Vec<Step>,
    next: usize,
    /// Frames left before the next step may run.
    settle: u32,
    /// Where the pointer was pressed last frame, to release it this frame.
    release: Option<egui::Pos2>,
    /// What the last frame drew, for `click`.
    shapes: Vec<egui::epaint::ClippedShape>,
    /// Set by `shot`, taken by the renderer for the frame it is drawing.
    shot: Option<PathBuf>,
    quit: bool,
}

static SCRIPT: Mutex<Option<Script>> = Mutex::new(None);

fn folder() -> PathBuf {
    std::env::var_os("PLONK_UI_SHOTS").map_or_else(|| PathBuf::from("."), PathBuf::from)
}

/// Read the script named by `PLONK_UI_SCRIPT`, if any. Call once at start.
pub fn start() {
    let Some(path) = std::env::var_os("PLONK_UI_SCRIPT") else { return };
    match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
        Ok(steps) => {
            *SCRIPT.lock().unwrap() = Some(Script { steps, settle: 30, ..Script::default() });
        }
        Err(error) => eprintln!("UI script: {error}"),
    }
}

pub fn active() -> bool {
    SCRIPT.lock().unwrap().is_some()
}

/// Before each egui frame: add the script's pointer and key events, and
/// return a command to run this frame.
pub fn before_frame(raw: &mut egui::RawInput) -> Option<crate::commands::Action> {
    let mut guard = SCRIPT.lock().unwrap();
    let script = guard.as_mut()?;
    if let Some(pos) = script.release.take() {
        raw.events.push(egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default(),
        });
    }
    if script.settle > 0 {
        script.settle -= 1;
        return None;
    }
    let step = script.steps.get(script.next)?.clone();
    script.next += 1;
    script.settle = SETTLE;
    match step {
        Step::Run(title) => {
            let action = command(&title);
            if action.is_none() {
                eprintln!("UI script: no command titled `{title}`");
            }
            return action;
        }
        Step::Click(label) => match find_label(&script.shapes, &label) {
            Some(pos) => {
                raw.events.push(egui::Event::PointerMoved(pos));
                raw.events.push(egui::Event::PointerButton {
                    pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default(),
                });
                script.release = Some(pos);
            }
            None => eprintln!("UI script: no `{label}` on screen"),
        },
        Step::Key(name) => match key(&name) {
            Some(key) => {
                for pressed in [true, false] {
                    raw.events.push(egui::Event::Key {
                        key, physical_key: None, pressed, repeat: false, modifiers: Default::default(),
                    });
                }
            }
            None => eprintln!("UI script: unknown key `{name}`"),
        },
        Step::Type(text) => raw.events.push(egui::Event::Text(text)),
        Step::Wait(frames) => script.settle = frames,
        Step::Shot(name) => script.shot = Some(folder().join(format!("{name}.png"))),
        Step::Quit => script.quit = true,
    }
    None
}

/// After each egui frame: remember what was drawn and keep frames coming.
pub fn after_frame(ctx: &egui::Context, output: &egui::FullOutput) {
    let mut guard = SCRIPT.lock().unwrap();
    if let Some(script) = guard.as_mut() {
        script.shapes = output.shapes.clone();
        ctx.request_repaint();
    }
}

/// The file the renderer should save the frame it is drawing to.
pub fn take_shot() -> Option<PathBuf> {
    SCRIPT.lock().unwrap().as_mut()?.shot.take()
}

/// True once the script has reached `quit`.
pub fn quit() -> bool {
    SCRIPT.lock().unwrap().as_ref().is_some_and(|s| s.quit)
}

/// Turn a read-back frame into RGBA, whatever order the surface uses.
pub fn to_rgba(format: wgpu::TextureFormat, mut pixels: Vec<u8>) -> Vec<u8> {
    if matches!(format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb) {
        pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    }
    pixels.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_lines_parse_into_steps() {
        let steps = parse("# a comment\nrun Customise toolbar\n\nclick Reset to default\nkey Escape\ntype dark\nwait 12\nshot shelf-after\nquit\n").unwrap();
        assert_eq!(steps, vec![
            Step::Run("Customise toolbar".into()),
            Step::Click("Reset to default".into()),
            Step::Key("Escape".into()),
            Step::Type("dark".into()),
            Step::Wait(12),
            Step::Shot("shelf-after".into()),
            Step::Quit,
        ]);
    }

    #[test]
    fn bad_script_lines_say_which_line() {
        assert!(parse("run\n").unwrap_err().contains("line 1"));
        assert!(parse("shot a\nwait soon\n").unwrap_err().contains("line 2"));
        assert!(parse("dance\n").unwrap_err().contains("unknown step"));
    }

    #[test]
    fn commands_are_found_by_their_palette_title() {
        let first = crate::commands::all()[0];
        assert_eq!(command(&first.title.to_uppercase()), Some(first.action));
        assert_eq!(command("No such command at all"), None);
    }

    #[test]
    fn labels_are_found_in_drawn_shapes() {
        let ctx = egui::Context::default();
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label("Something else");
                let _ = ui.button("Reset to default");
            });
        });
        let pos = find_label(&output.shapes, "Reset to default").unwrap();
        assert!(ctx.screen_rect().contains(pos));
        assert!(find_label(&output.shapes, "Missing").is_none());
    }

    #[test]
    fn bgra_frames_become_rgba() {
        let px = to_rgba(wgpu::TextureFormat::Bgra8UnormSrgb, vec![1, 2, 3, 0]);
        assert_eq!(px, vec![3, 2, 1, 255]);
        assert_eq!(to_rgba(wgpu::TextureFormat::Rgba8Unorm, vec![1, 2, 3, 9]), vec![1, 2, 3, 255]);
    }
}
