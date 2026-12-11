//! The schematic's keyboard shortcuts and the wire being drawn.
//!
//! One table drives both what each key does and the cheat sheet, so the
//! sheet can never list a key that doesn't work.
use super::Tool;
use cad_sch::{elbow, Point};
use egui::Key;

/// Something a key does on the sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    AddPart,
    Use(Tool),
    Delete,
    Turn,
    Flip,
    /// Slide the selected part this far (five times as far with Shift).
    Nudge(i32, i32),
    Test,
    AutoColour,
    ZoomIn,
    ZoomOut,
    Fit,
    Help,
    Escape,
}

pub(super) struct Shortcut {
    pub keys: &'static [Key],
    pub action: Action,
    /// How the key is written on the cheat sheet.
    pub label: &'static str,
    pub what: &'static str,
}

const fn key(
    keys: &'static [Key],
    action: Action,
    label: &'static str,
    what: &'static str,
) -> Shortcut {
    Shortcut {
        keys,
        action,
        label,
        what,
    }
}

pub(super) const SHORTCUTS: &[Shortcut] = &[
    key(
        &[Key::A],
        Action::AddPart,
        "A",
        "Add a part (search by name, use or pin)",
    ),
    key(
        &[Key::V],
        Action::Use(Tool::Inspect),
        "V",
        "Select and move",
    ),
    key(&[Key::W], Action::Use(Tool::Wire), "W", "Draw a wire"),
    key(
        &[Key::L],
        Action::Use(Tool::Label),
        "L",
        "Name a net with a label",
    ),
    key(
        &[Key::J],
        Action::Use(Tool::Junction),
        "J",
        "Add or remove a junction dot",
    ),
    key(
        &[Key::P],
        Action::Use(Tool::Place),
        "P",
        "Place the library part",
    ),
    key(
        &[Key::H],
        Action::Use(Tool::Pan),
        "H",
        "Pan (or right-drag in any tool)",
    ),
    key(&[Key::R], Action::Turn, "R", "Turn the selected part"),
    key(&[Key::F], Action::Flip, "F", "Flip the selected part"),
    key(
        &[Key::Delete, Key::Backspace],
        Action::Delete,
        "⌫",
        "Remove the selected part or wire",
    ),
    key(
        &[Key::ArrowLeft],
        Action::Nudge(-1, 0),
        "← → ↑ ↓",
        "Nudge the selected part (Shift: 5×)",
    ),
    key(&[Key::ArrowRight], Action::Nudge(1, 0), "", ""),
    key(&[Key::ArrowUp], Action::Nudge(0, 1), "", ""),
    key(&[Key::ArrowDown], Action::Nudge(0, -1), "", ""),
    key(&[Key::T], Action::Test, "T", "Test the circuit"),
    key(&[Key::C], Action::AutoColour, "C", "Auto colours on or off"),
    key(&[Key::Plus, Key::Equals], Action::ZoomIn, "+", "Zoom in"),
    key(&[Key::Minus], Action::ZoomOut, "−", "Zoom out"),
    key(&[Key::Num0], Action::Fit, "0", "Fit the whole schematic"),
    key(
        &[Key::Slash, Key::Questionmark],
        Action::Help,
        "?",
        "Show these shortcuts",
    ),
    key(
        &[Key::Escape],
        Action::Escape,
        "Esc",
        "Cancel, then deselect",
    ),
];

/// Keys while a wire is being drawn; they win over the table above.
pub(super) const WIRE_KEYS: &[(&str, &str)] = &[
    ("Click", "Start, then add a bend"),
    ("Space", "Swap which way the next corner goes"),
    ("⌫", "Take back the last bend"),
    (
        "Enter / double-click",
        "Finish (clicking a pin or wire also finishes)",
    ),
    ("Esc", "Cancel the wire"),
];

/// Menu shortcuts that also work in the schematic.
pub(super) const MENU_KEYS: &[(&str, &str)] = &[
    ("⌘Z  ⇧⌘Z", "Undo, Redo"),
    ("⌘D", "Duplicate the selected part"),
    ("⌘S  ⌘O", "Save, Open"),
];

/// The key for an action, to show in tooltips.
pub(super) fn label_for(action: Action) -> Option<&'static str> {
    SHORTCUTS
        .iter()
        .find(|s| s.action == action && !s.label.is_empty())
        .map(|s| s.label)
}

/// Removes a press of `key` with no ⌘, Ctrl or Option held, and says
/// whether Shift was. Shift is allowed so "+" and "?" work on any layout.
pub(super) fn take(input: &mut egui::InputState, key: Key) -> Option<bool> {
    let mut shift = None;
    input.events.retain(|event| match event {
        egui::Event::Key {
            key: k,
            pressed: true,
            modifiers,
            ..
        } if *k == key
            && shift.is_none()
            && !modifiers.command
            && !modifiers.ctrl
            && !modifiers.alt =>
        {
            shift = Some(modifiers.shift);
            false
        }
        _ => true,
    });
    shift
}

/// Every action whose key was pressed this frame, in table order.
pub(super) fn pressed(input: &mut egui::InputState) -> Vec<(Action, bool)> {
    SHORTCUTS
        .iter()
        .filter_map(|s| {
            s.keys
                .iter()
                .find_map(|&k| take(input, k))
                .map(|shift| (s.action, shift))
        })
        .collect()
}

/// A wire being drawn, corner by corner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WirePath {
    /// Where it started, then each corner and click, in order.
    pub points: Vec<Point>,
    /// The next corner goes up or down first instead of across.
    pub vertical_first: bool,
    /// Started by pressing on the sheet: releasing elsewhere finishes it in
    /// one go, like the old drag-between-pins wire.
    pub dragging: bool,
    /// How many points there were before each click, so ⌫ undoes a whole
    /// click (its corner too).
    clicks: Vec<usize>,
}

impl WirePath {
    pub fn start(at: Point) -> Self {
        Self {
            points: vec![at],
            vertical_first: false,
            dragging: false,
            clicks: Vec::new(),
        }
    }

    pub fn last(&self) -> Point {
        *self
            .points
            .last()
            .expect("a wire path always has its start")
    }

    /// Started by pressing on the sheet, ready to finish on release.
    pub fn dragged_from(at: Point) -> Self {
        Self {
            dragging: true,
            ..Self::start(at)
        }
    }

    /// The corner and end if the wire went to `at` next.
    pub fn leg(&self, at: Point) -> [Point; 2] {
        [elbow(self.last(), at, self.vertical_first), at]
    }

    /// Run the wire on to `at` through one corner.
    pub fn extend(&mut self, at: Point) {
        self.clicks.push(self.points.len());
        for p in self.leg(at) {
            if p != self.last() {
                self.points.push(p);
            }
        }
    }

    /// Take back the last click (its corner too). False once nothing is left.
    pub fn back(&mut self) -> bool {
        match self.clicks.pop() {
            Some(len) => {
                self.points.truncate(len);
                true
            }
            None => false,
        }
    }

    /// How many clicks went into the wire after its start.
    pub fn bends(&self) -> usize {
        self.clicks.len()
    }

    /// The wire so far plus the leg to the pointer, for the preview.
    pub fn preview(&self, cursor: Option<Point>) -> Vec<Point> {
        let mut points = self.points.clone();
        if let Some(at) = cursor {
            points.extend(self.leg(at));
        }
        points
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_key_does_two_things() {
        let mut seen = Vec::new();
        for s in SHORTCUTS {
            for k in s.keys {
                assert!(!seen.contains(k), "{k:?} is bound twice");
                seen.push(*k);
            }
        }
    }

    #[test]
    fn every_tool_has_a_key() {
        use Tool::*;
        for tool in [Inspect, Pan, Place, Wire, Label, Junction] {
            assert!(label_for(Action::Use(tool)).is_some(), "{tool:?}");
        }
    }

    #[test]
    fn a_path_bends_where_you_click_and_backs_up() {
        let mut path = WirePath::start([0, 0]);
        path.extend([10, 5]);
        assert_eq!(path.points, vec![[0, 0], [10, 0], [10, 5]]);
        path.vertical_first = true;
        path.extend([20, 15]);
        assert_eq!(path.points.last(), Some(&[20, 15]));
        assert_eq!(path.points[3], [10, 15], "up first, then across");
        assert!(path.back());
        assert_eq!(path.points, vec![[0, 0], [10, 0], [10, 5]]);
        assert!(path.back());
        assert_eq!(path.points, vec![[0, 0]]);
        assert!(!path.back(), "nothing left: the wire is cancelled");
    }
}
