//! A top-down PCB workspace. Its board can be moved into Document storage at
//! integration; the editor accepts a borrowed Pcb and keeps only UI state.
use crate::schematic::{self, Canvas, AMBER, INK, MINT};
use cad_pcb::{NetId, PadKind, Pcb, Side, Xy};
use cad_sch::{fab, route, Schematic};
use egui::{Color32, Sense, Stroke, Vec2};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, mpsc,
    },
    time::Duration,
};

const TOP: Color32 = Color32::from_rgb(243, 119, 104);
const BOTTOM: Color32 = Color32::from_rgb(111, 160, 245);
const OTHER: Color32 = Color32::from_rgb(66, 78, 97);
const NET_HALO: Color32 = Color32::from_rgb(222, 132, 255);

fn net_halo(active: bool) -> Color32 {
    if active { NET_HALO } else { NET_HALO.gamma_multiply(0.5) }
}

/// Nominal battery-pack dimensions from one cell's V and mAh rating.
pub(crate) fn battery_pack_size(cell_v: f64, cell_mah: f64, series: u32, parallel: u32) -> Option<(f64, f64, f64)> {
    if series == 0 || parallel == 0 || !cell_v.is_finite() || !cell_mah.is_finite() || cell_v < 0.0 || cell_mah < 0.0 {
        return None;
    }
    let volts = cell_v * f64::from(series);
    let amp_hours = cell_mah * f64::from(parallel) / 1000.0;
    Some((volts, amp_hours, volts * amp_hours))
}

#[cfg(test)]
mod battery_pack_tests {
    use super::battery_pack_size;

    #[test]
    fn battery_pack_cases() {
        let cases = [
            (3.7, 2500.0, 1, 1, Some((3.7, 2.5, 9.25))),
            (3.7, 2500.0, 3, 2, Some((11.1, 5.0, 55.5))),
            (12.0, 1000.0, 2, 4, Some((24.0, 4.0, 96.0))),
            (3.7, 2500.0, 0, 1, None),
            (3.7, 2500.0, 1, 0, None),
            (3.7, 2500.0, 0, 0, None),
        ];
        for (v, mah, s, p, expected) in cases {
            match (battery_pack_size(v, mah, s, p), expected) {
                (Some(actual), Some(expected)) => {
                    for (actual, expected) in [actual.0, actual.1, actual.2].into_iter().zip([expected.0, expected.1, expected.2]) {
                        assert!((actual - expected).abs() < 1e-10, "{actual} != {expected}");
                    }
                }
                (None, None) => {}
                (actual, expected) => panic!("{actual:?} != {expected:?}"),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    Schematic,
    Board,
}

pub(crate) struct Workspace {
    pub(crate) tab: Option<Tab>,
    schematic: schematic::Editor,
    board: Editor,
    pub(crate) pcb: Pcb,
    scene_board_snapshot: Pcb,
    synced: Option<Schematic>,
    status: String,
    tester: crate::part_tester::PartTester,
}

impl Default for Workspace {
    fn default() -> Self {
        let pcb = Pcb::rectangle(70., 55.);
        Self {
            tab: None,
            schematic: schematic::Editor::default(),
            board: Editor::default(),
            scene_board_snapshot: pcb.clone(),
            pcb,
            synced: None,
            status: String::new(),
            tester: crate::part_tester::PartTester::default(),
        }
    }
}

impl Workspace {
    pub(crate) fn open_schematic(&mut self, path: PathBuf) {
        self.schematic.use_file(path);
        self.tab = Some(Tab::Schematic);
    }

    /// Edit menu commands: Undo, Redo and Duplicate on the schematic, Undo on the board.
    pub(crate) fn edit_command(&mut self, tag: i32) {
        match self.tab {
            Some(Tab::Schematic) => self.schematic.edit_command(tag),
            // Edit → Undo (⌘Z) on the board.
            Some(Tab::Board) if tag == 7 => {
                self.board.undo(&mut self.pcb, &mut self.synced, &mut self.schematic);
            }
            _ => {}
        }
    }

    pub(crate) fn file_command(&mut self, tag: i32, scene: Option<&Path>) {
        match tag {
            1 => {
                self.schematic.open(scene);
                self.tab = Some(Tab::Schematic);
            }
            2 | 3 => { self.schematic.save(scene, tag == 3); }
            _ => {}
        }
    }

    pub(crate) fn use_scene_board(&mut self, doc: &cad_model::Document) {
        if self.board_dirty() {
            return;
        }
        let pcb = crate::board::scene_board(doc).unwrap_or_else(|| Pcb::rectangle(70., 55.));
        if self.pcb != pcb {
            // A part moved in 3D changes the board but not what the schematic
            // sent it, so don't ask for the schematic to be sent again.
            let synced = self.synced.take().filter(|sent| sent.matches_board(&pcb));
            let was_tidying = self.board.tidying.is_some();
            self.replace_board(pcb);
            if was_tidying {
                self.board.status = TIDY_BOARD_CHANGED.into();
            }
            self.synced = synced;
        }
    }

    /// Show the scene's schematic. Older scenes kept theirs in a `.cassch` file
    /// of the same name next to the scene: that one is brought in, and the
    /// returned note says so. The scene then needs saving to keep it.
    pub(crate) fn use_scene_schematic(
        &mut self,
        doc: &mut cad_model::Document,
        scene: Option<&Path>,
    ) -> Option<String> {
        if !doc.schematic().is_empty() {
            let status = match cad_sch::decode_with_notice(&doc.schematic().join("\n")) {
                Ok((design, notice)) => {
                    self.schematic.use_scene(design, notice.as_deref().unwrap_or(""));
                    return None;
                }
                Err(error) => format!("The schematic in this scene could not be read: {error}"),
            };
            // Leave the scene's lines alone so nothing is lost.
            self.schematic.use_scene(cad_sch::Schematic::default(), &status);
            return Some(status);
        }
        let old = scene.map(|path| path.with_extension("cassch")).filter(|path| path.is_file());
        let Some(old) = old else {
            self.schematic.use_scene(cad_sch::Schematic::default(), "");
            return None;
        };
        const MAX_SCHEMATIC_BYTES: u64 = 16 * 1024 * 1024;
        let name = old.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match cad_io::read_text_limited(&old, MAX_SCHEMATIC_BYTES)
            .and_then(|text| cad_sch::decode_with_notice(&text))
        {
            Ok((design, _)) => {
                let status = format!("Brought in the schematic from {name}. Save the scene to keep it inside the scene file.");
                doc.set_schematic(crate::schematic::scene_lines(&design));
                self.schematic.use_scene(design, &status);
                Some(status)
            }
            Err(error) => {
                let status = format!("Could not bring in {name}: {error}");
                self.schematic.use_scene(cad_sch::Schematic::default(), &status);
                Some(status)
            }
        }
    }

    /// Copy schematic edits into the scene, so ⌘S, autosave and save on quit
    /// keep them. Returns whether anything changed.
    pub(crate) fn sync_schematic(&mut self, doc: &mut cad_model::Document) -> bool {
        let Some(lines) = self.schematic.scene_lines() else {
            return false;
        };
        doc.set_schematic(lines);
        self.schematic.mark_in_scene();
        true
    }

    pub(crate) fn reset_scene_board(&mut self, doc: &cad_model::Document) {
        let pcb = crate::board::scene_board(doc).unwrap_or_else(|| Pcb::rectangle(70., 55.));
        self.replace_board(pcb);
    }

    /// A CAD version is a new scene snapshot even if it carries exactly the
    /// same PCB. Copper undo from the previous scene must not cross that
    /// boundary. Keep independent board navigation and controls when the
    /// geometry is unchanged, and leave the separately saved schematic alone.
    pub(crate) fn restore_scene_board(&mut self, doc: &cad_model::Document) {
        let pcb = crate::board::scene_board(doc).unwrap_or_else(|| Pcb::rectangle(70., 55.));
        if !self.board_dirty() && self.pcb.same_design(&pcb) {
            self.pcb = pcb.clone();
            self.scene_board_snapshot = pcb;
            self.board.undo.clear();
            self.board.invalidate();
            self.board.status.clear();
            self.synced = None;
        } else {
            self.replace_board(pcb);
        }
    }

    fn replace_board(&mut self, pcb: Pcb) {
        self.pcb = pcb.clone();
        self.scene_board_snapshot = pcb;
        self.board = Editor::default();
        self.synced = None;
    }

    fn board_dirty(&self) -> bool {
        self.pcb != self.scene_board_snapshot
    }

    pub(crate) fn sync_board(
        &mut self,
        doc: &mut cad_model::Document,
        kernel: &cad_occt::OcctKernel,
    ) -> Result<Option<String>, String> {
        self.sync_board_with(|pcb| crate::board::update(doc, kernel, pcb))
    }

    fn sync_board_with(
        &mut self,
        update: impl FnOnce(&Pcb) -> Result<String, String>,
    ) -> Result<Option<String>, String> {
        if !self.board_dirty() {
            return Ok(None);
        }
        let status = update(&self.pcb)?;
        self.scene_board_snapshot = self.pcb.clone();
        Ok(Some(status))
    }

    fn apply_board_requests(&mut self) {
        if let Some(reference) = self.board.put_back.take() {
            self.put_back(&reference);
        }
    }

    /// Put a part that was left off the board back on, as one undo step.
    fn put_back(&mut self, reference: &str) {
        let Some(was_off) = off_board_flag(self.schematic.design(), reference) else {
            return;
        };
        let before = self.pcb.clone();
        let mut design = self.schematic.design().clone();
        design.set_off_board(reference, false);
        match design.update_board_from(&mut self.pcb, self.synced.as_ref()) {
            Ok(update) => {
                self.board.push_undo(Undo {
                    board: before,
                    prior_sync: Some(self.synced.replace(design)),
                    flag: Some(OffBoard { reference: reference.into(), off: was_off }),
                });
                self.schematic.set_off_board(reference, false);
                self.board.invalidate();
                self.board.selected = self.pcb.footprints.iter().position(|f| f.reference == reference);
                self.board.status = format!("Put {reference} back on the board. {}", board_status(update));
            }
            Err(error) => {
                self.board.status = format!("Couldn't put {reference} back: {error}");
            }
        }
    }

    pub(crate) fn set_status(&mut self, status: String) {
        self.status = status;
    }

    pub(crate) fn use_diagnostics(&mut self, diagnostics: crate::diagnostics::Diagnostics) {
        self.schematic.use_diagnostics(diagnostics);
    }

    pub(crate) fn confirm_schematic_close(&mut self, scene: Option<&Path>) -> bool {
        self.schematic.confirm_close(scene)
    }

    pub(crate) fn pcb_recovery_contents(&self) -> Option<String> {
        self.board_dirty().then(|| cad_pcb::kicad::write(&self.pcb))
    }

    pub(crate) fn preserve_on_exit(
        &self,
        files: &crate::files::Files,
        board: Option<String>,
        schematic: Option<String>,
    ) {
        for (extension, contents) in [
            ("cassch", schematic.or_else(|| self.schematic.recovery_contents())),
            ("kicad_pcb", board),
        ] {
            if let Some(contents) = contents {
                use crate::diagnostics::{Event, Operation, Outcome};
                let saved = files.preserve_electronics(extension, contents.as_bytes());
                files.diagnostics().record(Event::new(Operation::Recovery,
                    if saved.is_ok() { Outcome::Ok } else { Outcome::Error }));

            }
        }
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context, scene: Option<&Path>) {
        if self.tab.is_none() {
            return;
        }
        egui::TopBottomPanel::top("ecad-workspace").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("← 3D Design").clicked() {
                    self.tab = None;
                }
                ui.separator();
                ui.selectable_value(&mut self.tab, Some(Tab::Schematic), "Schematic");
                ui.selectable_value(&mut self.tab, Some(Tab::Board), "Board");
                ui.separator();
                if ui
                    .button("Part tester…")
                    .on_hover_text("Try one part on a supply: will it survive, and what resistor does it need?")
                    .clicked()
                {
                    self.tester.open = true;
                }
                if !self.status.is_empty() {
                    ui.weak(&self.status);
                }
            });
        });
        match self.tab {
            Some(Tab::Schematic) => {
                let request = self.schematic.show(ctx, scene);
                if request != schematic::Request::Nothing {
                    let before = self.pcb.clone();
                    let design = self.schematic.design();
                    match design.update_board_from(&mut self.pcb, self.synced.as_ref()) {
                        Ok(update) => {
                            if before != self.pcb {
                                self.board.checkpoint_with_sync(before, self.synced.clone());
                            }
                            self.board.invalidate();
                            self.synced = Some(design.clone());
                            self.status = board_status(update);
                            // Leaving the electronics tabs builds the board in 3D.
                            self.tab = match request {
                                schematic::Request::ShowIn3D => None,
                                _ => Some(Tab::Board),
                            };
                            ctx.request_repaint();
                        }
                        Err(error) => self.status = error,
                    }
                }
            }
            Some(Tab::Board) => {
                let stale = self.synced.as_ref().map_or_else(
                    || !self.schematic.design().symbols.is_empty(),
                    |previous| {
                        previous != self.schematic.design() || !previous.matches_board(&self.pcb)
                    },
                );
                self.board.show(ctx, &mut self.pcb, stale, &mut self.synced, &mut self.schematic);
                self.apply_board_requests();
            }
            None => ctx.request_repaint(),
        }
        if self.tab.is_some() && self.board.tidying.is_some() {
            if self.board.poll_tidy(&mut self.pcb) {
                ctx.request_repaint_after(Duration::from_millis(50));
            } else {
                ctx.request_repaint();
            }
        }
        self.tester.show(ctx);
    }
}

fn off_board_flag(design: &Schematic, reference: &str) -> Option<bool> {
    design.symbols.iter()
        .find(|s| s.reference == reference && !cad_sch::rail(&s.part))
        .map(|s| s.off_board)
}

/// What the board got from the schematic, in words.
fn board_status(update: cad_sch::BoardUpdate) -> String {
    let mut parts = vec!["Board updated from the schematic.".to_owned()];
    if let Some([w, h]) = update.grown {
        parts.push(format!("It grew to {w} × {h} mm so every part fits."));
    }
    if update.removed > 0 {
        parts.push(format!("{} changed tracks or vias need rerouting.", update.removed));
    }
    parts.join(" ")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Route,
    Move,
    InspectNet,
}
#[derive(Clone, Copy)]
struct Anchor {
    at: Xy,
    net: NetId,
}
#[derive(Clone, Copy)]
struct Moving {
    index: usize,
    origin: Xy,
    position: Xy,
}

/// Net numbers are PCB-local. Keep the name and the physical assigned
/// pad identities so a renumbered or reconnected net can't inherit focus.
#[derive(Clone, Debug, PartialEq, Eq)]
struct NetFocus {
    id: NetId,
    name: String,
    pads: Vec<(String, usize, String)>,
}

impl NetFocus {
    fn from_board(pcb: &Pcb, id: NetId) -> Option<Self> {
        if id == NetId(0) { return None; }
        let name = pcb.nets.get(id.0)?.name.clone();
        let mut pads: Vec<_> = pcb.footprints.iter().flat_map(|part| {
            part.pads.iter().enumerate()
                .filter(move |(_, pad)| pad.kind != PadKind::Hole && pad.net == id)
                .map(move |(index, pad)| (part.reference.clone(), index, pad.number.clone()))
        }).collect();
        pads.sort();
        if pads.is_empty() && !pcb.tracks.iter().any(|track| track.net == id)
            && !pcb.vias.iter().any(|via| via.net == id) {
            return None;
        }
        Some(Self { id, name, pads })
    }

    fn is_current(&self, pcb: &Pcb) -> bool {
        Self::from_board(pcb, self.id).as_ref() == Some(self)
    }
}

struct Editor {
    side: Side,
    tool: Tool,
    anchor: Option<Anchor>,
    moving: Option<Moving>,
    selected: Option<usize>,
    camera_zoom: f32,
    pan: Vec2,
    status: String,
    undo: Vec<Undo>,
    checks: Option<Checks>,
    courtyard_spacing_mm: f64,
    highlighted_net: Option<NetFocus>,
    size: Xy,
    adding: String,
    search: String,
    /// A part to put back on the board, chosen from "Left off the board".
    put_back: Option<String>,
    /// Tidy wiring running on a background thread.
    tidying: Option<Tidying>,
    trace: TraceCalc,
}

/// The "Trace width" calculator's inputs.
struct TraceCalc {
    request: cad_pcb::trace_width::Request,
    net: Option<NetId>,
}

const TIDY_BOARD_CHANGED: &str = "The board changed while tidying, so nothing was applied. Try again.";

struct Tidying {
    start: Pcb,
    cancel: Arc<AtomicBool>,
    edited: bool,
    result: mpsc::Receiver<Result<(route::Wired, Pcb), String>>,
}

impl Drop for Tidying {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Whether a schematic part is left off the board.
struct OffBoard {
    reference: String,
    off: bool,
}

struct Undo {
    board: Pcb,
    prior_sync: Option<Option<Schematic>>,
    /// Restored on undo: whether the part was left off the board.
    flag: Option<OffBoard>,
}

struct Checks {
    issues: Vec<route::Issue>,
    selected_issue: Option<usize>,
    courtyard_gaps: Vec<cad_pcb::CourtyardGap>,
    links: Vec<route::Airwire>,
    outline: Vec<Vec<Xy>>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            side: Side::Top,
            tool: Tool::Route,
            anchor: None,
            moving: None,
            selected: None,
            camera_zoom: 1.,
            pan: Vec2::ZERO,
            status: String::new(),
            undo: Vec::new(),
            checks: None,
            courtyard_spacing_mm: 1.0,
            highlighted_net: None,
            size: [70., 55.],
            adding: "MountingHole_M3".into(),
            search: String::new(),
            put_back: None,
            tidying: None,
            trace: TraceCalc {
                request: cad_pcb::trace_width::Request::default(),
                net: None,
            },
        }
    }
}

impl Editor {
    /// Lay the board's parts out neatly, as one undo step.
    pub(crate) fn tidy(&mut self, pcb: &mut Pcb, spacing: cad_sch::Spacing) {
        let before = pcb.clone();
        match cad_sch::tidy_board(pcb, spacing) {
            Ok(_) if *pcb == before => self.status = "Already tidy.".into(),
            Ok(done) => {
                self.checkpoint(before);
                self.invalidate();
                let how = match spacing {
                    cad_sch::Spacing::Spread => "Spread out",
                    cad_sch::Spacing::Compact => "Packed",
                };
                let mut status = format!("{how} {} parts.", done.moved);
                if let Some([w, h]) = done.grown {
                    status.push_str(&format!(" The board grew to {w:.0} × {h:.0} mm to fit."));
                }
                if done.cleared > 0 {
                    status.push_str(&format!(" Cleared {} tracks and vias, since the parts moved. Undo brings them back.", done.cleared));
                }
                self.status = status;
            }
            Err(error) => self.status = error,
        }
    }

    /// Take a part off the board, with the tracks that only led to it, as one
    /// undo step. A schematic part is then left off the board.
    fn remove_part(
        &mut self,
        pcb: &mut Pcb,
        index: usize,
        synced: &mut Option<Schematic>,
        schematic: &mut schematic::Editor,
    ) {
        let Some(part) = pcb.footprints.get(index) else {
            return;
        };
        let reference = part.reference.clone();
        let nets: BTreeSet<NetId> = part.pads.iter().map(|p| p.net).filter(|&n| n != NetId(0)).collect();
        let before = pcb.clone();
        pcb.footprints.remove(index);
        let cleared = drop_dangling(pcb, &nets);
        let current_flag = off_board_flag(schematic.design(), &reference);
        // A part deleted on the sheet may still be on the last board sent.
        let was_off = current_flag.or_else(|| synced.as_ref().and_then(|sent| off_board_flag(sent, &reference)));
        self.push_undo(Undo {
            board: before,
            prior_sync: Some(synced.clone()),
            flag: was_off.map(|off| OffBoard { reference: reference.clone(), off }),
        });
        if let Some(sent) = synced {
            sent.set_off_board(&reference, true);
        }
        if was_off.is_some() {
            schematic.set_off_board(&reference, true);
        }
        self.invalidate();
        self.status = format!("Took {reference} off the board.");
        if cleared > 0 {
            self.status.push_str(&format!(" Cleared {cleared} tracks and vias that led to it."));
        }
        self.status.push_str(" Undo puts it back.");
        if current_flag.is_some() {
            self.status.push_str(" It stays in the schematic, left off the board; Put back returns it.");
        }
    }

    fn undo(&mut self, pcb: &mut Pcb, synced: &mut Option<Schematic>, schematic: &mut schematic::Editor) {
        let Some(undo) = self.undo.pop() else {
            return;
        };
        if let Some(run) = &mut self.tidying {
            run.edited = true;
        }
        *pcb = undo.board;
        if let Some(previous) = undo.prior_sync {
            *synced = previous;
        }
        if let Some(OffBoard { reference, off }) = undo.flag {
            schematic.set_off_board(&reference, off);
        }
        self.invalidate();
        self.status = "Board edit undone.".into();
    }

    /// Reroute every connection so tracks don't overlap, as one undo step.
    /// The routing runs on a background thread; `poll_tidy` applies it.
    fn tidy_wiring(&mut self, pcb: &Pcb) {
        if self.tidying.is_some() {
            return;
        }
        let start = pcb.clone();
        let mut work = start.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (send, result) = mpsc::channel();
        if std::thread::Builder::new()
            .spawn(move || {
                let done = route::tidy_wiring_with(&mut work, &flag);
                let _ = send.send(done.map(|done| (done, work)));
            })
            .is_err()
        {
            self.status = "Couldn't start tidying wiring. Try again.".into();
            return;
        }
        self.tidying = Some(Tidying { start, cancel, edited: false, result });
        self.status = "Tidying wiring…".into();
    }

    /// Ask a running "Tidy wiring" to give up; the board stays as it is.
    fn stop_tidy(&mut self) {
        if let Some(run) = &self.tidying {
            run.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Apply a finished result and report whether the worker is still running.
    fn poll_tidy(&mut self, pcb: &mut Pcb) -> bool {
        let Some(run) = &self.tidying else {
            return false;
        };
        let done = match run.result.try_recv() {
            Ok(finished) => finished,
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => Err("Tidying wiring stopped unexpectedly. Try again.".into()),
        };
        let run = self.tidying.take().expect("checked above");
        if run.cancel.load(Ordering::Relaxed) {
            self.status = "Stopped tidying. The board is unchanged.".into();
        } else if run.edited || *pcb != run.start {
            self.status = TIDY_BOARD_CHANGED.into();
        } else {
            self.apply_tidy(pcb, done);
        }
        false
    }

    /// Block until a running "Tidy wiring" has finished and been taken in.
    #[cfg(test)]
    fn finish_tidy(&mut self, pcb: &mut Pcb) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while self.poll_tidy(pcb) {
            assert!(std::time::Instant::now() < deadline, "tidying did not finish");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn apply_tidy(&mut self, pcb: &mut Pcb, done: Result<(route::Wired, Pcb), String>) {
        match done {
            Ok((done, work)) if work == *pcb && done.unrouted.is_empty() => {
                self.status = "The wiring is already tidy.".into();
            }
            Ok((done, work)) => {
                // Nothing could be routed at all: no change, so no undo step.
                if work != *pcb {
                    let before = std::mem::replace(pcb, work);
                    self.checkpoint(before);
                    self.invalidate();
                }
                let mut status = format!("Routed {} connections", done.routed);
                match done.vias {
                    0 => status.push('.'),
                    1 => status.push_str(" with 1 via."),
                    n => status.push_str(&format!(" with {n} vias.")),
                }
                match done.unrouted.len() {
                    0 => {}
                    1 => status.push_str(&format!(" Couldn't fit {}; move a part to make room and try again.", done.unrouted[0])),
                    n => status.push_str(&format!(" Couldn't fit {n} connections ({}); move parts apart or Tidy → Spread out, then try again.", done.unrouted.join(", "))),
                }
                self.status = status;
            }
            Err(error) => self.status = error,
        }
    }

    fn checkpoint(&mut self, before: Pcb) {
        self.push_undo(Undo {
            board: before,
            prior_sync: None,
            flag: None,
        });
    }

    fn checkpoint_with_sync(&mut self, before: Pcb, previous: Option<Schematic>) {
        self.push_undo(Undo {
            board: before,
            prior_sync: Some(previous),
            flag: None,
        });
    }

    fn push_undo(&mut self, undo: Undo) {
        if let Some(run) = &mut self.tidying {
            run.edited = true;
        }
        if self.undo.len() == 40 {
            self.undo.remove(0);
        }
        self.undo.push(undo);
    }

    fn invalidate(&mut self) {
        self.anchor = None;
        self.moving = None;
        self.selected = None;
        self.checks = None;
        self.highlighted_net = None;
    }

    fn set_lcsc(&mut self, pcb: &mut Pcb, index: usize, code: String) {
        if pcb.footprints[index].lcsc == code {
            return;
        }
        self.checkpoint(pcb.clone());
        pcb.footprints[index].lcsc = code;
        if let Some(checks) = &mut self.checks {
            checks.selected_issue = None;
        }
    }

    fn show(
        &mut self,
        ctx: &egui::Context,
        pcb: &mut Pcb,
        stale: bool,
        synced: &mut Option<Schematic>,
        schematic: &mut schematic::Editor,
    ) {
        let spacing = self.courtyard_spacing_mm;
        let issue_count = self
            .checks
            .get_or_insert_with(|| Checks {
                issues: route::drc(pcb),
                selected_issue: None,
                courtyard_gaps: pcb.courtyard_gaps_below(spacing),
                links: route::ratsnest(pcb),
                outline: route::outline(pcb).unwrap_or_default(),
            })
            .issues
            .len();
        if self.highlighted_net.as_ref().is_some_and(|net| !net.is_current(pcb)) {
            self.highlighted_net = None;
        }
        egui::TopBottomPanel::top("board-tools").show(ctx,|ui|{
            ui.horizontal_wrapped(|ui|{
                let routing=ui.selectable_value(&mut self.tool,Tool::Route,"Route").changed();
                let moving=ui.selectable_value(&mut self.tool,Tool::Move,"Move part").changed();
                let inspecting=ui.selectable_value(&mut self.tool,Tool::InspectNet,"Inspect net")
                    .on_hover_text("Click copper or a pad to highlight its assigned net without editing.").changed();
                if routing || moving || inspecting {
                    self.anchor=None; self.moving=None;
                }
                ui.separator();
                let top=ui.selectable_value(&mut self.side,Side::Top,"Top").changed();
                let bottom=ui.selectable_value(&mut self.side,Side::Bottom,"Bottom").changed();
                if top || bottom {self.anchor=None;}
                if ui.add_enabled(self.anchor.is_some(),egui::Button::new("Cancel route")).clicked(){self.anchor=None;}
                ui.separator();
                ui.add_enabled_ui(!pcb.footprints.is_empty(), |ui| {
                    ui.menu_button("Tidy", |ui| {
                        if ui.button("Spread out").on_hover_text("Even rows across the whole board, connected parts side by side.").clicked() {
                            self.tidy(pcb, cad_sch::Spacing::Spread);
                            ui.close_menu();
                        }
                        if ui.button("Compact").on_hover_text("Pack the parts close together in the middle of the board.").clicked() {
                            self.tidy(pcb, cad_sch::Spacing::Compact);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.add_enabled(self.tidying.is_none(), egui::Button::new("Tidy wiring")).on_hover_text("Clear every track and via, then route each connection again so no tracks overlap. Parts stay where they are.").clicked() {
                            self.tidy_wiring(pcb);
                            ui.close_menu();
                        }
                    });
                });
                if let Some(run) = &self.tidying {
                    let stopping = run.cancel.load(Ordering::Relaxed);
                    ui.label(if stopping { "Stopping…" } else { "Tidying wiring…" });
                    if ui.add_enabled(!stopping, egui::Button::new("Stop")).clicked() {
                        self.stop_tidy();
                    }
                }
                if ui.add_enabled(!self.undo.is_empty(),egui::Button::new("Undo")).clicked(){
                    self.undo(pcb, synced, schematic);
                }
                ui.separator();
                if ui.add_enabled(!stale && issue_count==0 && !pcb.footprints.is_empty(),egui::Button::new("Export for JLCPCB"))
                    .on_disabled_hover_text("Send the latest schematic to the board and clear the design-rule issues first.")
                    .clicked(){
                    self.export(pcb);
                }
            });
        });
        let mut jump = None;
        egui::SidePanel::right("board-settings")
            .default_width(235.)
            .show(ctx, |ui| {
                crate::units::section_header(ui, "Board");
                if stale {
                    ui.colored_label(
                        AMBER,
                        "Schematic changed. Send it to the board before exporting.",
                    );
                }
                if let Some((lo, hi)) = pcb.bounds() {
                    ui.weak(format!(
                        "{:.1} × {:.1} mm · 2 layers",
                        hi[0] - lo[0],
                        hi[1] - lo[1]
                    ));
                }
                ui.collapsing("Board outline", |ui| {
                    ui.horizontal(|ui| {
                        for (label, dim) in ["W", "H"].into_iter().zip(&mut self.size) {
                            ui.label(label);
                            ui.add(
                                egui::DragValue::new(dim)
                                    .clamp_range(5. ..=500.)
                                    .suffix(" mm"),
                            );
                        }
                    });
                    if ui.button("Set rectangular outline").clicked() {
                        self.checkpoint(pcb.clone());
                        pcb.outline = Pcb::rectangle(self.size[0], self.size[1]).outline;
                        self.checks = None;
                    }
                });
                ui.collapsing("Add a part", |ui| {
                    crate::part_tester::picker(ui, "board", &mut self.search, &[], &mut self.adding);
                    if ui
                        .button("Place on board")
                        .on_hover_text("Board-only parts, like mounting holes. Parts from the schematic arrive with Send to board.")
                        .clicked()
                    {
                        self.add_part(pcb);
                    }
                });
                ui.collapsing("Trace width", |ui| self.trace_width_panel(ui, pcb));
                if let Some((index, part)) = self.selected
                    .and_then(|i| pcb.footprints.get(i).map(|part| (i, part)))
                {
                    ui.separator();
                    ui.label(format!("{} · {}", part.reference, part.value));
                    let named_pins = |fp: &cad_pcb::Footprint| fp.pads.iter().map(|pad| cad_pcb::library::pin_name(&fp.value, &pad.number)).collect::<Vec<_>>();
                    let first_pins = named_pins(part);
                    for other in pcb.footprints.iter().filter(|other| other.reference != part.reference && !other.pads.is_empty()) {
                        let second_pins = named_pins(other);
                        // Only show a comparison when both parts have at least one library-defined pin name.
                        if first_pins.iter().any(Option::is_some) && second_pins.iter().any(Option::is_some) {
                            let message = match cad_pcb::library::compare_pin_order(&first_pins, &second_pins) {
                                cad_pcb::library::PinOrderCheck::Match => "pin names and order match".to_owned(),
                                cad_pcb::library::PinOrderCheck::CountMismatch { first, second } => format!("pin count differs ({first} vs {second})"),
                                cad_pcb::library::PinOrderCheck::MissingName { pin, .. } => format!("pin {pin} has no name to compare"),
                                cad_pcb::library::PinOrderCheck::Reordered { pin, first, second } => format!("pin {pin} differs: {first} vs {second}"),
                            };
                            ui.weak(format!("{} ↔ {}: {message}", part.reference, other.reference));
                        }
                    }
                    if let Some(pitch) = cad_pcb::library::pitch(part) {
                        ui.label(format!("Pin pitch: {:.2} mm", pitch));
                    }
                    if !part.purpose.is_empty() {
                        ui.label(egui::RichText::new(format!("Used for: {}", part.purpose)).color(crate::schematic::PURPOSE));
                    }
                    let mut code = part.lcsc.clone();
                    let code_edit = ui.horizontal(|ui| {
                        ui.label("LCSC");
                        ui.add(egui::TextEdit::singleline(&mut code).hint_text("C123456"))
                    }).inner;
                    if code_edit.changed() {
                        self.set_lcsc(pcb, index, code);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Rotate 90°").clicked() {
                            self.rotate_part(pcb, index);
                        }
                        if ui.button("Remove from board").on_hover_text("Takes the part off the board (⌫). A schematic part stays in the schematic, left off the board.").clicked() {
                            self.remove_part(pcb, index, synced, schematic);
                        }
                    });
                }
                let mut left_off = schematic.design().off_board().peekable();
                if left_off.peek().is_some() {
                    ui.separator();
                    ui.strong("Left off the board");
                    for part in left_off {
                        let what = if part.purpose.is_empty() { &part.value } else { &part.purpose };
                        ui.horizontal(|ui| {
                            ui.label(&part.reference).on_hover_text(what);
                            if ui.small_button("Put back").on_hover_text("Puts the part back on the board from the schematic.").clicked() {
                                self.put_back = Some(part.reference.clone());
                            }
                        });
                    }
                }
                if let Some(net) = &self.highlighted_net {
                    ui.separator();
                    ui.colored_label(NET_HALO, format!("Highlighted: {}", net.name));
                    let tracks = pcb.tracks.iter().filter(|t| t.net == net.id).count();
                    let vias = pcb.vias.iter().filter(|v| v.net == net.id).count();
                    let count = |n: usize, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
                    ui.label(format!("{} · {} · {}", count(net.pads.len(), "pad"), count(tracks, "track"), count(vias, "via")));
                    if let Some(checks) = &self.checks {
                        let links = checks.links.iter().filter(|l| l.net == net.id).count();
                        ui.weak(format!("{links} remaining airwire link{} (not an electrical pass)", if links == 1 { "" } else { "s" }));
                    }
                    if ui.button("Clear highlight").clicked() {
                        self.highlighted_net = None;
                    }
                }
                if let Some(anchor) = self.anchor {
                    ui.separator();
                    ui.colored_label(MINT, pcb.net_name(anchor.net));
                    if ui.button("Rip up this net").clicked() {
                        self.checkpoint(pcb.clone());
                        pcb.tracks.retain(|t| t.net != anchor.net);
                        pcb.vias.retain(|v| v.net != anchor.net);
                        self.invalidate();
                    }
                }
                ui.separator();
                if let Some(checks) = &mut self.checks {
                    ui.strong(format!("Design rules · {}", checks.issues.len()));
                    ui.weak(format!("{} connections left", checks.links.len()));
                    let changed = ui.add(egui::DragValue::new(&mut self.courtyard_spacing_mm)
                        .clamp_range(0.1..=10.0).speed(0.1).suffix(" mm courtyard spacing")).changed();
                    if changed {
                        checks.courtyard_gaps = pcb.courtyard_gaps_below(self.courtyard_spacing_mm);
                    }
                    ui.strong(format!("Close courtyards · {}", checks.courtyard_gaps.len()));
                    egui::ScrollArea::vertical().max_height(130.).show(ui, |ui| {
                        for gap in &checks.courtyard_gaps {
                            ui.label(format!("{} ↔ {} · {:.2} mm", gap.first, gap.second, gap.gap_mm));
                        }
                    });
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for (index, issue) in checks.issues.iter().enumerate() {
                            let [x, y] = issue.at;
                            if ui.selectable_label(
                                checks.selected_issue == Some(index),
                                egui::RichText::new(&issue.detail).color(AMBER),
                            )
                            .on_hover_text(format!("Jump to X {x:.2} · Y {y:.2} mm"))
                            .clicked()
                            {
                                checks.selected_issue = Some(index);
                                jump = Some(issue.at);
                                if let Some(side) = issue.side.filter(|&side| side != self.side) {
                                    self.side = side;
                                    self.anchor = None;
                                }
                            }
                        }
                    });
                }
            });
        egui::TopBottomPanel::bottom("board-status").show(ctx,|ui|{
            ui.label(if self.status.is_empty() {
                match self.tool {
                    Tool::Route=>"Drag from a pad to route, or drag a part to move it. V places a via at the cursor and switches layers. Esc cancels.",
                    Tool::Move=>"Drag a footprint. Use Undo if moving it disconnects existing copper.",
                    Tool::InspectNet=>"Click a pad, track or via on this layer to inspect its net. No edits. Esc clears.",
                }
            }else{&self.status});
        });
        egui::CentralPanel::default().show(ctx, |ui| self.canvas(ui, pcb, synced, schematic, jump));
        if self.checks.is_none() {
            ctx.request_repaint();
        }
    }

    /// How wide tracks must be for a current, and which tracks fall short.
    fn trace_width_panel(&mut self, ui: &mut egui::Ui, pcb: &Pcb) {
        use cad_pcb::trace_width::{trace_width, Layer};
        let calc = &mut self.trace;
        ui.horizontal(|ui| {
            ui.label("Current");
            ui.add(egui::DragValue::new(&mut calc.request.current_a).speed(0.05).clamp_range(0. ..=100.).suffix(" A"));
        });
        ui.horizontal(|ui| {
            ui.label("Copper");
            for (oz, label) in [(0.5, "½ oz"), (1., "1 oz"), (2., "2 oz")] {
                ui.selectable_value(&mut calc.request.copper_oz, oz, label);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Heat rise");
            ui.add(egui::DragValue::new(&mut calc.request.rise_c).clamp_range(0. ..=100.).suffix(" °C"));
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut calc.request.layer, Layer::Outer, "Outer layer");
            ui.selectable_value(&mut calc.request.layer, Layer::Inner, "Inner layer");
        });
        match trace_width(calc.request) {
            Ok(w) => {
                ui.strong(format!("{} minimum, {} suggested", crate::units::mm(w.minimum_mm), crate::units::mm(w.suggested_mm)));
                if pcb.rules.track_width + 1e-9 < w.minimum_mm {
                    ui.colored_label(AMBER, format!(
                        "Your default track width ({:.2} mm) is too thin for this current.",
                        pcb.rules.track_width
                    ));
                }
                let chosen = calc.net.filter(|n| n.0 < pcb.nets.len());
                egui::ComboBox::from_label("Check net")
                    .selected_text(chosen.map_or("None", |n| pcb.net_name(n)))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut calc.net, None, "None");
                        for (i, net) in pcb.nets.iter().enumerate() {
                            ui.selectable_value(&mut calc.net, Some(NetId(i)), &net.name);
                        }
                    });
                if let Some(net) = chosen {
                    let thin = pcb.tracks.iter()
                        .filter(|t| t.net == net && t.width + 1e-9 < w.minimum_mm)
                        .count();
                    if thin > 0 {
                        ui.colored_label(AMBER, format!("{thin} track(s) on {} are narrower than {}.", pcb.net_name(net), crate::units::mm(w.minimum_mm)));
                    } else {
                        ui.weak("Every track on this net is wide enough.");
                    }
                }
            }
            Err(why) => {
                ui.colored_label(AMBER, why);
            }
        }
    }

    /// Put the chosen part in the middle of the board, ready to drag.
    fn add_part(&mut self, pcb: &mut Pcb) {
        let prefix = cad_sch::prefix(&self.adding);
        let reference = (1..)
            .map(|i| format!("{prefix}{i}"))
            .find(|name| pcb.footprints.iter().all(|f| f.reference != *name))
            .unwrap();
        let centre = pcb
            .bounds()
            .map_or([35., 27.5], |(lo, hi)| [(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.]);
        let Some(part) = cad_pcb::library::part(&self.adding, &reference, centre, 0.) else {
            return;
        };
        self.checkpoint(pcb.clone());
        pcb.footprints.push(part);
        self.invalidate();
        self.selected = Some(pcb.footprints.len() - 1);
        self.tool = Tool::Move;
        self.status = format!("Added {reference}. Drag it where it goes.");
    }

    fn export(&mut self, pcb: &Pcb) {
        let files = match fab::files(pcb) {
            Ok(files) => files,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        let Some(parent) = rfd::FileDialog::new()
            .set_title("Choose where to save the JLCPCB upload set")
            .pick_folder()
        else {
            return;
        };
        for suffix in 1..=1000 {
            let folder = parent.join(if suffix == 1 {
                "Plonk-JLCPCB".into()
            } else {
                format!("Plonk-JLCPCB-{suffix}")
            });
            match files.write(&folder) {
                Ok(()) => {
                    self.status = format!(
                        "Exported gerbers.zip and assembly CSVs to {}",
                        folder.display()
                    );
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    self.status = format!("Export failed. {error}");
                    return;
                }
            }
        }
        self.status = "Choose another folder for this upload set.".into();
    }

    fn canvas(
        &mut self,
        ui: &mut egui::Ui,
        board: &mut Pcb,
        synced: &mut Option<Schematic>,
        schematic: &mut schematic::Editor,
        jump: Option<Xy>,
    ) {
        let (response, painter) = ui.allocate_painter(
            ui.available_size().max(Vec2::splat(2.)),
            Sense::click_and_drag(),
        );
        let mut canvas = Canvas::new(
            ui,
            &response,
            board.bounds().unwrap_or(([0., 0.], [70., 55.])),
            &mut self.camera_zoom,
            &mut self.pan,
        );
        if let Some(at) = jump {
            canvas.center_on(at, response.rect.center(), &mut self.pan);
        }
        canvas.grid(&painter, response.rect);
        let mouse = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos())
            .filter(|&p| response.rect.contains(p));
        let press = ui
            .input(|i| i.pointer.press_origin())
            .map(|p| canvas.world(p));
        let release = response.drag_stopped_by(egui::PointerButton::Primary);
        let tolerance = f64::from(5. / canvas.scale).min(2.);
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.anchor = None;
            self.moving = None;
            self.status.clear();
            self.highlighted_net = None;
        }
        // ⌫ or Delete takes the selected part off the board.
        if let Some(index) = self.selected.filter(|_| {
            self.moving.is_none()
                && !ui.ctx().wants_keyboard_input()
                && ui.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace))
        }) {
            self.remove_part(board, index, synced, schematic);
        }
        // Right-click a part for what you can do with it.
        if response.secondary_clicked() {
            self.selected = mouse.and_then(|p| part_at(board, canvas.world(p)));
            self.anchor = None;
        }
        let mut action = None;
        if self.selected.is_some() {
            response.context_menu(|ui| {
                if let Some(part) = self.selected.and_then(|i| board.footprints.get(i)) {
                    ui.label(egui::RichText::new(&part.reference).strong());
                    if ui.button("Rotate 90°").clicked() {
                        action = Some(false);
                        ui.close_menu();
                    }
                    if ui.button("Remove from board   ⌫").clicked() {
                        action = Some(true);
                        ui.close_menu();
                    }
                }
            });
        }
        match (action, self.selected) {
            (Some(true), Some(index)) => self.remove_part(board, index, synced, schematic),
            (Some(false), Some(index)) => self.rotate_part(board, index),
            _ => {}
        }
        if self.tool == Tool::Route {
            let dragging = response.drag_started_by(egui::PointerButton::Primary);
            if dragging && self.anchor.is_none() {
                self.anchor = press.and_then(|p| copper_anchor(board, self.side, p, tolerance));
                self.selected = press.and_then(|p| part_at(board, p));
                // Dragging a part's body (not a pad) moves the part, so parts
                // stay movable without switching tools.
                if self.anchor.is_none() {
                    self.moving = self.selected.zip(press).map(|(index, origin)| Moving {
                        index,
                        origin,
                        position: board.footprints[index].at,
                    });
                }
            }
            let cursor = mouse.map(|p| canvas.world(p));
            if let Some(p) = cursor.filter(|_| {
                !ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::V))
            }) {
                if let Some(anchor) = self.anchor {
                    self.commit_route(board, anchor, snap(p), true);
                }
            }
            if let Some(p) = cursor.filter(|_| {
                self.moving.is_none() && (response.clicked() || release)
            }) {
                if let Some(anchor) = self.anchor {
                    let candidate = copper_anchor(board, self.side, p, tolerance);
                    if candidate.is_some_and(|other| other.net != anchor.net) {
                        self.status = "That copper belongs to a different net.".into();
                    } else {
                        let end = candidate.map_or_else(|| snap(p), |other| other.at);
                        if end != anchor.at
                            && self.commit_route(board, anchor, end, false)
                            && candidate.is_some()
                        {
                            self.anchor = None;
                        }
                    }
                } else if response.clicked() {
                    self.anchor = copper_anchor(board, self.side, p, tolerance);
                    self.selected = part_at(board, p);
                    if self.anchor.is_none() {
                        self.status =
                            "Start on a pad or routed copper with an assigned net.".into();
                    } else {
                        self.status.clear();
                    }
                }
            }
        } else if self.tool == Tool::Move {
            if response.drag_started_by(egui::PointerButton::Primary) {
                self.selected = press.and_then(|p| part_at(board, p));
                self.moving = self.selected.zip(press).map(|(index, origin)| Moving {
                    index,
                    origin,
                    position: board.footprints[index].at,
                });
            }
            if !release && response.clicked() {
                self.selected = mouse.and_then(|p| part_at(board, canvas.world(p)));
            }
        } else if response.clicked() {
            // Inspection uses the same copper hit test, including unassigned
            // pads/copper so selecting them clears any previous highlight.
            self.highlighted_net = mouse
                .and_then(|p| copper_at(board, self.side, canvas.world(p), tolerance, false))
                .and_then(|hit| NetFocus::from_board(board, hit.net));
            self.status.clear();
        }
        // Both tools can drag a part: follow the pointer, drop it on release.
        if let Some((moving, mouse)) = self.moving.as_mut().zip(mouse) {
            let current = canvas.world(mouse);
            moving.position = dragged(board.footprints[moving.index].at, moving.origin, current);
        }
        if release {
            if let Some(moving) = self.moving.take().filter(|_| mouse.is_some()) {
                self.drop_part(board, moving.index, moving.position);
            }
        }
        let highlighted = self.highlighted_net.as_ref().map(|net| net.id);
        if let Some(checks) = &self.checks {
            for poly in &checks.outline {
                painter.add(egui::Shape::closed_line(
                    poly.iter().map(|&p| canvas.screen(p)).collect(),
                    Stroke::new(1.7, MINT),
                ));
            }
            for link in &checks.links {
                let (a, b) = (canvas.screen(link.start), canvas.screen(link.end));
                let steps = (a.distance(b) / 9.).ceil().clamp(1., 250.) as usize;
                for i in (0..steps).step_by(2) {
                    painter.line_segment(
                        [
                            a.lerp(b, i as f32 / steps as f32),
                            a.lerp(b, (i + 1) as f32 / steps as f32),
                        ],
                        if Some(link.net) == highlighted {
                            Stroke::new(2., NET_HALO)
                        } else {
                            Stroke::new(1., Color32::from_rgb(188, 173, 100))
                        },
                    );
                }
            }
            for gap in &checks.courtyard_gaps {
                painter.line_segment(
                    [canvas.screen(gap.first_point), canvas.screen(gap.second_point)],
                    Stroke::new(2., Color32::from_rgb(235, 72, 72)),
                );
            }
        }
        let layer_color = |side| if side == Side::Top { TOP } else { BOTTOM };
        for t in &board.tracks {
            let color = if t.side == self.side {
                layer_color(t.side)
            } else {
                OTHER
            };
            let points = [canvas.screen(t.start), canvas.screen(t.end)];
            let width = (t.width as f32 * canvas.scale).max(1.);
            if Some(t.net) == highlighted {
                painter.line_segment(points, Stroke::new(width + 4., net_halo(t.side == self.side)));
            }
            painter.line_segment(points, Stroke::new(width, color));
        }
        for v in &board.vias {
            let p = canvas.screen(v.at);
            let radius = (v.diameter as f32 * canvas.scale / 2.).max(2.);
            painter.circle_filled(p, radius, MINT);
            painter.circle_filled(p, v.drill as f32 * canvas.scale / 2., schematic::BG);
            if Some(v.net) == highlighted {
                painter.circle_stroke(p, radius + 2.5, Stroke::new(2., NET_HALO));
            }
        }
        for (index, part) in board.footprints.iter().enumerate() {
            let moved = self.moving.filter(|m| m.index == index).map(|m| {
                let mut copy = part.clone();
                copy.at = m.position;
                copy
            });
            let part = moved.as_ref().unwrap_or(part);
            let color = if self.selected == Some(index) {
                AMBER
            } else {
                INK
            };
            if let Some((a, b)) = part.courtyard {
                let corners =
                    [a, [b[0], a[1]], b, [a[0], b[1]]].map(|p| canvas.screen(part.to_board(p)));
                painter.add(egui::Shape::closed_line(
                    corners.to_vec(),
                    Stroke::new(1., color.gamma_multiply(0.65)),
                ));
            }
            for p in &part.pads {
                let active = route::pad_on_layer(part, p, self.side);
                let at = canvas.screen(part.pad_position(p));
                if p.kind != PadKind::Hole {
                    let fill = if active {
                        layer_color(self.side)
                    } else {
                        OTHER
                    };
                    let outline: Vec<_> = route::pad_outline(part, p, 0.)
                        .into_iter()
                        .map(|p| canvas.screen(p))
                        .collect();
                    if Some(p.net) == highlighted {
                        painter.add(egui::Shape::closed_line(outline.clone(), Stroke::new(3., net_halo(active))));
                    }
                    painter.add(egui::Shape::convex_polygon(outline, fill, Stroke::NONE));
                }
                if let Some(d) = p.drill {
                    painter.circle_filled(at, d as f32 * canvas.scale / 2., schematic::BG);
                }
                if active && canvas.scale >= 9. {
                    painter.text(
                        at,
                        egui::Align2::CENTER_CENTER,
                        &p.number,
                        egui::FontId::monospace(8.),
                        INK,
                    );
                }
            }
            painter.text(
                canvas.screen(part.at) + Vec2::new(0., -8.),
                egui::Align2::CENTER_BOTTOM,
                &part.reference,
                egui::FontId::proportional(12.),
                color,
            );
            // What the part is for, just under it.
            if let Some((lo, hi)) = part.bounds().filter(|_| !part.purpose.is_empty()) {
                let (a, b) = (canvas.screen(lo), canvas.screen(hi));
                painter.text(
                    egui::pos2(0.5 * (a.x + b.x), a.y.max(b.y) + 3.),
                    egui::Align2::CENTER_TOP,
                    &part.purpose,
                    egui::FontId::proportional(11.),
                    crate::schematic::PURPOSE,
                );
            }
        }
        if let Some((anchor, pos)) = self.anchor.zip(mouse) {
            let end = copper_anchor(board, self.side, canvas.world(pos), tolerance)
                .filter(|target| target.net == anchor.net)
                .map_or_else(|| snap(canvas.world(pos)), |target| target.at);
            let [x, y] = [end[0] - anchor.at[0], end[1] - anchor.at[1]];
            let d = x.abs().min(y.abs());
            let kink = [anchor.at[0] + d.copysign(x), anchor.at[1] + d.copysign(y)];
            painter.add(egui::Shape::line(
                [anchor.at, kink, end].map(|p| canvas.screen(p)).to_vec(),
                Stroke::new(1.45, AMBER),
            ));
        }
        if let Some(checks) = &self.checks {
            for gap in &checks.courtyard_gaps {
                let a = canvas.screen(gap.first_point);
                let b = canvas.screen(gap.second_point);
                painter.circle_filled(a, 3., Color32::from_rgb(235, 72, 72));
                painter.circle_filled(b, 3., Color32::from_rgb(235, 72, 72));
            }
            for issue in checks
                .issues
                .iter()
                .filter(|i| i.side.is_none_or(|side| side == self.side))
            {
                painter.circle_stroke(canvas.screen(issue.at), 5., Stroke::new(1.2, AMBER));
            }
            if let Some(index) = checks.selected_issue {
                let at = canvas.screen(checks.issues[index].at);
                painter.circle_stroke(at, 9., Stroke::new(2.5, AMBER));
            }
        }
    }

    fn rotate_part(&mut self, pcb: &mut Pcb, index: usize) {
        self.checkpoint(pcb.clone());
        let part = &mut pcb.footprints[index];
        part.rotation_deg = (part.rotation_deg + 90.).rem_euclid(360.);
        self.checks = None;
    }

    /// Put a dragged part down where it was dropped, as one undo step.
    fn drop_part(&mut self, board: &mut Pcb, index: usize, at: Xy) {
        if board.footprints[index].at == at {
            return;
        }
        self.checkpoint(board.clone());
        board.footprints[index].at = at;
        self.checks = None;
        self.status = format!(
            "Moved {}. Tidy → Tidy wiring reroutes any tracks it left behind.",
            board.footprints[index].reference
        );
    }

    fn commit_route(&mut self, board: &mut Pcb, anchor: Anchor, end: Xy, through: bool) -> bool {
        let attempt = (|| {
            let track = route::route(board, anchor.net, self.side, anchor.at, end)?;
            let via = through
                .then(|| route::via(board, anchor.net, end))
                .transpose()?;
            Ok::<_, String>((track, via))
        })();
        match attempt {
            Ok((tracks, via)) => {
                if tracks.is_empty() && via.is_none() {
                    return false;
                }
                self.checkpoint(board.clone());
                board.tracks.extend(tracks);
                if let Some(via) = via {
                    board.vias.push(via);
                    self.side = if self.side == Side::Top {
                        Side::Bottom
                    } else {
                        Side::Top
                    };
                }
                self.anchor = Some(Anchor {
                    at: end,
                    net: anchor.net,
                });
                self.checks = None;
                self.status.clear();
                true
            }
            Err(error) => {
                self.status = error;
                false
            }
        }
    }
}

/// Remove tracks and vias of `nets` that no longer lead anywhere: a track end
/// that touches no pad, via or other track of its net goes, and so on until
/// what's left joins up. A track that something tees into part-way along is
/// only cut back to that tee, so the copper beyond it stays joined. Returns
/// how many tracks and vias went or were cut back.
fn drop_dangling(pcb: &mut Pcb, nets: &BTreeSet<NetId>) -> usize {
    let before = (pcb.tracks.clone(), pcb.vias.len());
    let near = |a: Xy, b: Xy| distance(a, b) < 1e-3;
    // How far along `t` the point nearest `p` lies (0 at the start, 1 at the end).
    let along = |t: &cad_pcb::Track, p: Xy| {
        let (d, q) = ([t.end[0] - t.start[0], t.end[1] - t.start[1]], [p[0] - t.start[0], p[1] - t.start[1]]);
        let length = d[0] * d[0] + d[1] * d[1];
        if length > 0. { ((q[0] * d[0] + q[1] * d[1]) / length).clamp(0., 1.) } else { 0. }
    };
    let point = |t: &cad_pcb::Track, k: f64| [t.start[0] + k * (t.end[0] - t.start[0]), t.start[1] + k * (t.end[1] - t.start[1])];
    // A track can end anywhere along another track (a tee), not just at its ends.
    let on = |t: &cad_pcb::Track, p: Xy| distance(p, point(t, along(t, p))) <= 0.5 * t.width;
    // Each pad's copper, so a track ending anywhere on a pad (not only at its
    // middle) counts as joined.
    let pads: Vec<(NetId, Xy, Vec<Xy>)> = pcb
        .footprints
        .iter()
        .flat_map(|f| f.pads.iter().map(move |p| (p.net, f.pad_position(p), route::pad_outline(f, p, 0.))))
        .collect();
    let on_pad = |net: NetId, at: Xy, reach: f64| {
        pads.iter().any(|(n, centre, outline)| *n == net && (distance(*centre, at) <= 1e-3 || touches(outline, at, reach)))
    };
    // Split the tracks of `nets` wherever other copper of the net joins them
    // part-way, remembering which track each piece came from.
    let mut pieces: Vec<(usize, cad_pcb::Track)> = Vec::new();
    for (i, t) in pcb.tracks.iter().enumerate() {
        let mut cuts: Vec<f64> = Vec::new();
        if nets.contains(&t.net) {
            let joins = pcb
                .tracks
                .iter()
                .enumerate()
                .filter(|&(j, other)| j != i && other.net == t.net)
                .flat_map(|(_, other)| [other.start, other.end])
                .chain(pcb.vias.iter().filter(|v| v.net == t.net).map(|v| v.at))
                .chain(pads.iter().filter(|(n, ..)| *n == t.net).map(|(_, centre, _)| *centre));
            for p in joins {
                let k = along(t, p);
                if on(t, p) && !near(point(t, k), t.start) && !near(point(t, k), t.end) {
                    cuts.push(k);
                }
            }
            cuts.sort_by(f64::total_cmp);
            cuts.dedup_by(|a, b| near(point(t, *a), point(t, *b)));
        }
        let mut from = t.start;
        for k in cuts {
            let to = point(t, k);
            pieces.push((i, cad_pcb::Track { start: from, end: to, ..*t }));
            from = to;
        }
        pieces.push((i, cad_pcb::Track { start: from, ..*t }));
    }
    loop {
        let tracks: Vec<cad_pcb::Track> = pieces.iter().map(|(_, t)| *t).collect();
        let vias = pcb.vias.clone();
        let joined = |net: NetId, at: Xy, me: usize, reach: f64| {
            on_pad(net, at, reach)
                || vias.iter().any(|v| v.net == net && distance(v.at, at) <= 0.5 * v.diameter)
                || tracks.iter().enumerate().any(|(i, t)| i != me && t.net == net && on(t, at))
        };
        let before = pieces.len() + pcb.vias.len();
        let mut i = 0;
        pieces.retain(|(_, t)| {
            let me = i;
            i += 1;
            !nets.contains(&t.net) || (joined(t.net, t.start, me, 0.5 * t.width) && joined(t.net, t.end, me, 0.5 * t.width))
        });
        // A via that no track or pad reaches any more.
        pcb.vias.retain(|v| {
            !nets.contains(&v.net)
                || pieces.iter().any(|(_, t)| t.net == v.net && (near(t.start, v.at) || near(t.end, v.at) || on(t, v.at)))
                || on_pad(v.net, v.at, 0.5 * v.diameter)
        });
        if pieces.len() + pcb.vias.len() == before {
            break;
        }
    }
    // Join the pieces of a track back up where they all stayed.
    let mut tracks: Vec<(usize, cad_pcb::Track)> = Vec::new();
    for (origin, piece) in pieces {
        match tracks.last_mut() {
            Some((last, t)) if *last == origin && t.end == piece.start => t.end = piece.end,
            _ => tracks.push((origin, piece)),
        }
    }
    let vias = before.1 - pcb.vias.len();
    let kept = tracks.iter().filter(|(origin, t)| before.0[*origin] == *t).count();
    pcb.tracks = tracks.into_iter().map(|(_, t)| t).collect();
    before.0.len() - kept + vias
}

/// Whether `p` is inside a convex `outline`, or within `reach` of it.
fn touches(outline: &[Xy], p: Xy, reach: f64) -> bool {
    let n = outline.len();
    if n < 3 {
        return false;
    }
    let edge = |i: usize| (outline[i], outline[(i + 1) % n]);
    let side = |(a, b): (Xy, Xy)| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
    let signs: Vec<f64> = (0..n).map(|i| side(edge(i))).collect();
    if signs.iter().all(|&s| s >= 0.) || signs.iter().all(|&s| s <= 0.) {
        return true;
    }
    (0..n).any(|i| {
        let (a, b) = edge(i);
        let d = [b[0] - a[0], b[1] - a[1]];
        let length = d[0] * d[0] + d[1] * d[1];
        let k = if length > 0. { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / length).clamp(0., 1.) } else { 0. };
        distance(p, [a[0] + k * d[0], a[1] + k * d[1]]) <= reach
    })
}

/// Where a part dragged from `origin` to `current` lands, on the 0.1 mm grid.
fn dragged(start: Xy, origin: Xy, current: Xy) -> Xy {
    snap([start[0] + current[0] - origin[0], start[1] + current[1] - origin[1]])
}

fn snap(at: Xy) -> Xy {
    at.map(|x| (x * 10.).round() / 10.)
}
fn distance(a: Xy, b: Xy) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
fn part_at(pcb: &Pcb, p: Xy) -> Option<usize> {
    pcb.footprints
        .iter()
        .enumerate()
        .rev()
        .find(|(_, f)| {
            f.bounds()
                .is_some_and(|(lo, hi)| (0..2).all(|i| (lo[i]..=hi[i]).contains(&p[i])))
        })
        .map(|(i, _)| i)
}

fn copper_anchor(pcb: &Pcb, side: Side, p: Xy, tolerance: f64) -> Option<Anchor> {
    copper_at(pcb, side, p, tolerance, true)
}

fn copper_at(pcb: &Pcb, side: Side, p: Xy, tolerance: f64, assigned_only: bool) -> Option<Anchor> {
    if let Some(pad) = route::pick_pad(pcb, side, p, tolerance).filter(|hit| !assigned_only || hit.net != NetId(0)) {
        return Some(Anchor {
            at: pad.at,
            net: pad.net,
        });
    }
    let through = pcb
        .vias
        .iter()
        .filter(|v| (!assigned_only || v.net != NetId(0)) && distance(v.at, p) <= v.diameter / 2. + tolerance)
        .map(|v| Anchor {
            at: v.at,
            net: v.net,
        });
    let traces = pcb
        .tracks
        .iter()
        .filter(|t| t.side == side && (!assigned_only || t.net != NetId(0)))
        .filter_map(|t| {
            let [x, y] = [t.end[0] - t.start[0], t.end[1] - t.start[1]];
            let denom = x * x + y * y;
            let fraction = if denom > 0. {
                (((p[0] - t.start[0]) * x + (p[1] - t.start[1]) * y) / denom).clamp(0., 1.)
            } else {
                0.
            };
            let at = [t.start[0] + fraction * x, t.start[1] + fraction * y];
            (distance(at, p) <= t.width / 2. + tolerance).then_some(Anchor { at, net: t.net })
        });
    through
        .chain(traces)
        .min_by(|a, b| distance(p, a.at).total_cmp(&distance(p, b.at)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_position(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_position(shape, label)),
            _ => None,
        }
    }

    #[test]
    fn clicking_design_rules_centres_and_highlights_the_issue_until_a_board_edit() {
        let mut board = Pcb::rectangle(40., 30.);
        let net = board.net("Signal");
        board.tracks.extend([
            cad_pcb::Track { start: [4., 5.], end: [8., 5.], width: 0.08, side: Side::Top, net },
            cad_pcb::Track { start: [28., 22.], end: [34., 22.], width: 0.10, side: Side::Bottom, net },
        ]);
        let before = board.clone();
        let issues = route::drc(&board);
        assert_eq!(issues.len(), 2);
        let mut editor = Editor {
            camera_zoom: 4.,
            pan: Vec2::splat(5000.),
            ..Editor::default()
        };
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000., 700.));
        let frame = |editor: &mut Editor, board: &mut Pcb, events| {
            ctx.run(
                egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
                |ctx| editor.show(ctx, board, false, &mut None, &mut schematic::Editor::default()),
            )
        };
        let highlight = |output: &egui::FullOutput| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Circle(ring) if ring.stroke.width == 2.5 && ring.stroke.color == AMBER => {
                    Some(ring.center)
                }
                _ => None,
            })
        };
        frame(&mut editor, &mut board, Vec::new());
        let mut output = frame(&mut editor, &mut board, Vec::new());
        assert_eq!(highlight(&output), None);
        for index in [1, 0] {
            let row = output.shapes.iter()
                .find_map(|shape| text_position(&shape.shape, &issues[index].detail))
                .unwrap();
            let click = |pressed| egui::Event::PointerButton {
                pos: row, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
            };
            frame(&mut editor, &mut board, vec![egui::Event::PointerMoved(row), click(true)]);
            output = frame(&mut editor, &mut board, vec![click(false)]);

            let center = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == schematic::BG => Some(rect.rect.center()),
                _ => None,
            }).unwrap();
            assert!(highlight(&output).unwrap().distance(center) < 0.01);
            assert_eq!(editor.camera_zoom, 4.);
            assert_eq!(editor.side, issues[index].side.unwrap());
            assert_eq!(editor.checks.as_ref().unwrap().selected_issue, Some(index));
            assert_eq!(board, before);
            assert!(editor.undo.is_empty());

            output = frame(&mut editor, &mut board, Vec::new());
            assert!(highlight(&output).unwrap().distance(center) < 0.01);
        }

        editor.add_part(&mut board);
        let output = frame(&mut editor, &mut board, Vec::new());
        assert_eq!(highlight(&output), None);
    }

    #[test]
    fn editing_a_parts_lcsc_saves_it_with_the_scene_and_supports_undo() {
        let mut workspace = Workspace { tab: Some(Tab::Board), ..Workspace::default() };
        workspace.pcb.footprints.push(
            cad_pcb::library::part("R_0805", "R1", [10., 10.], 0.).unwrap(),
        );
        let mut doc = cad_model::Document::default();
        let kernel = crate::test_engine::kernel();
        workspace.sync_board(&mut doc, &kernel).unwrap();
        workspace.board.selected = Some(0);
        let ctx = egui::Context::default();
        let frame = |workspace: &mut Workspace, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000., 700.))),
                    events,
                    ..Default::default()
                },
                |ctx| workspace.show(ctx, None),
            )
        };
        frame(&mut workspace, Vec::new());
        let output = frame(&mut workspace, Vec::new());
        let pos = output.shapes.iter()
            .find_map(|shape| text_position(&shape.shape, "C123456"))
            .unwrap();
        let click = |pressed| egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
        };
        frame(&mut workspace, vec![egui::Event::PointerMoved(pos), click(true)]);
        frame(&mut workspace, vec![click(false)]);
        frame(&mut workspace, vec![egui::Event::Text("C98765".into())]);

        assert_eq!(workspace.pcb.footprint("R1").unwrap().lcsc, "C98765");
        assert!(workspace.board_dirty());
        assert!(workspace.sync_board(&mut doc, &kernel).unwrap().is_some());
        let mut reopened = Workspace::default();
        reopened.reset_scene_board(&doc);
        assert_eq!(reopened.pcb.footprint("R1").unwrap().lcsc, "C98765");

        workspace.edit_command(7);
        assert!(workspace.pcb.footprint("R1").unwrap().lcsc.is_empty());
    }

    #[test]
    fn the_schematic_lives_in_the_scene_and_edits_flow_back() {
        let mut workspace = Workspace::default();
        let mut doc = cad_model::Document::default();
        doc.set_schematic(vec!["cassch 1".into(), "symbol R_0805 R1 0 0 10k".into()]);
        assert_eq!(workspace.use_scene_schematic(&mut doc, None), None);
        assert_eq!(workspace.schematic.design().symbols[0].reference, "R1");
        assert!(!workspace.sync_schematic(&mut doc), "opening is not an edit");

        workspace.schematic.design_mut().labels.insert([0, 0], "SIGNAL".into());
        assert!(workspace.sync_schematic(&mut doc));
        assert!(doc.schematic().iter().any(|line| line.contains("SIGNAL")));
        assert!(!workspace.sync_schematic(&mut doc), "copied once per change");

        // Another scene without a schematic starts empty, and stays empty in the file.
        let mut other = cad_model::Document::default();
        assert_eq!(workspace.use_scene_schematic(&mut other, None), None);
        assert!(workspace.schematic.design().symbols.is_empty());
        assert!(!workspace.sync_schematic(&mut other));
        assert!(other.schematic().is_empty());
    }

    #[test]
    fn an_older_scene_brings_in_its_cassch_file_once() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let scene = scratch.path().join("Lamp.cadscene");
        let old = scratch.path().join("Lamp.cassch");
        std::fs::write(&old, "cassch 1\nsymbol R_0805 R7 0 0 220\n").unwrap();
        let mut workspace = Workspace::default();
        let mut doc = cad_model::Document::default();
        let note = workspace.use_scene_schematic(&mut doc, Some(&scene)).unwrap();
        assert!(note.contains("Lamp.cassch"), "{note}");
        assert!(doc.schematic().iter().any(|line| line.contains("R7")), "now inside the scene");
        assert_eq!(workspace.schematic.design().symbols[0].reference, "R7");
        assert!(old.exists(), "the old file is left alone");

        // Once the scene holds a schematic, the file next to it is ignored.
        std::fs::write(&old, "cassch 1\nsymbol R_0805 R9 0 0 1k\n").unwrap();
        assert_eq!(workspace.use_scene_schematic(&mut doc, Some(&scene)), None);
        assert_eq!(workspace.schematic.design().symbols[0].reference, "R7");

        // Deleting every part keeps an empty schematic in the scene, so the old
        // file's parts don't come back on the next open.
        *workspace.schematic.design_mut() = cad_sch::Schematic::default();
        assert!(workspace.sync_schematic(&mut doc));
        assert!(!doc.schematic().is_empty());
        assert_eq!(workspace.use_scene_schematic(&mut doc, Some(&scene)), None);
        assert!(workspace.schematic.design().symbols.is_empty());
    }

    #[test]
    fn saved_version_restore_isolates_old_board_undo_even_for_identical_copper() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let kernel = crate::engine_setting::Kernel::default();
        let mut doc = cad_model::Document::default();
        let mut workspace = Workspace::default();
        workspace.schematic.design_mut().place("R_0805", [0, 0]).unwrap();
        let schematic = workspace.schematic.design().clone();
        let net = workspace.pcb.net("signal");
        workspace.board.checkpoint(workspace.pcb.clone());
        workspace.pcb.tracks.push(cad_pcb::Track {
            side: Side::Top, start: [10., 10.], end: [20., 10.], width: 0.3, net,
        });
        assert!(workspace.sync_board(&mut doc, &kernel).unwrap().is_some());
        assert!(!workspace.board_dirty());
        assert_eq!(workspace.board.undo.len(), 1);
        workspace.board.side = Side::Bottom;
        workspace.board.camera_zoom = 1.4;
        workspace.board.pan = Vec2::new(12., -8.);
        workspace.synced = Some(schematic.clone());
        let pcb = crate::board::scene_board(&doc).unwrap();
        // The scene copy also remembers the KiCad file's layout; compare the board itself.
        let board = |p: &Pcb| (p.outline.clone(), p.thickness_mm, p.nets.clone(), p.footprints.clone(), p.tracks.clone(), p.vias.clone());
        assert_eq!(board(&pcb), board(&workspace.pcb));
        assert_eq!(pcb.tracks.len(), 1);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let path = scratch.path().join("Version.cadscene");
        std::fs::write(&path, bytes).unwrap();
        let version = |path| crate::versions::Version {
            path, name: "Before CAD edit".into(), auto: false, saved: std::time::SystemTime::now(),
        };
        doc.add(cad_model::Body::new([100., 0., 0.], [5.; 3]).unwrap());
        let before = doc.bodies().to_vec();
        let mut exploded = crate::exploded::Preview::default();
        let mut animator = crate::animation::Editor::default();
        let mut motion = crate::motion_studio::MotionStudio::default();
        let mut fits = crate::fit_check::FitCheckPanel::default();
        assert!(crate::restore_version_and_reset_previews(&mut doc, None,
            &version(scratch.path().join("missing.cadscene")),
            &mut exploded, &mut animator, &mut motion, &mut fits, &mut workspace).is_err());
        assert_eq!(workspace.board.undo.len(), 1);
        assert_eq!(board(&workspace.pcb), board(&pcb));
        assert_eq!(workspace.schematic.design(), &schematic);
        assert_eq!(doc.bodies(), before);

        // A dirty board must not be discarded simply because a valid CAD
        // version can be loaded. Keep the current board and scene intact.
        workspace.pcb.thickness_mm = 2.;
        assert!(workspace.board_dirty());
        let blocked = crate::restore_version_and_reset_previews(&mut doc, None, &version(path.clone()),
            &mut exploded, &mut animator, &mut motion, &mut fits, &mut workspace).unwrap_err();
        assert!(blocked.contains("Save the current board"));
        assert_eq!(workspace.pcb.thickness_mm, 2.);
        assert_eq!(workspace.board.undo.len(), 1);
        assert_eq!(doc.bodies(), before);
        workspace.pcb.thickness_mm = pcb.thickness_mm;
        assert!(!workspace.board_dirty());

        assert!(crate::restore_version_and_reset_previews(&mut doc, None, &version(path),
            &mut exploded, &mut animator, &mut motion, &mut fits, &mut workspace).is_ok());
        assert_eq!(crate::board::scene_board(&doc).unwrap(), pcb);
        assert_eq!(board(&workspace.pcb), board(&pcb));
        // Entering Electronics only replaces the editor if the PCB differs.
        // This identical PCB therefore used to retain the old undo history.
        workspace.use_scene_board(&doc);
        workspace.tab = Some(Tab::Board);
        let ctx = egui::Context::default();
        let frame = |workspace: &mut Workspace, events| ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1400., 900.))),
                events, ..Default::default()
            }, |ctx| workspace.show(ctx, None));
        fn find(shape: &egui::Shape) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text == "Undo" => Some(text.pos + text.galley.size() / 2.),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
                _ => None,
            }
        }
        let output = frame(&mut workspace, vec![]);
        let undo = output.shapes.iter().find_map(|s| find(&s.shape)).expect("visible board Undo");
        let press = |pressed| egui::Event::PointerButton {
            pos: undo, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
        };
        frame(&mut workspace, vec![egui::Event::PointerMoved(undo), press(true)]);
        frame(&mut workspace, vec![press(false)]);
        let update = workspace.sync_board(&mut doc, &kernel).unwrap();
        assert_eq!(crate::board::scene_board(&doc).unwrap(), pcb,
            "an old copper Undo changed the restored version's identical PCB");
        assert!(update.is_none(), "restored PCB must not gain an old edit");
        assert_eq!(doc.history_depth(), 0);
        assert!(workspace.board.undo.is_empty());
        assert_eq!(workspace.board.side, Side::Bottom);
        assert_eq!(workspace.board.camera_zoom, 1.4);
        assert_eq!(workspace.board.pan, Vec2::new(12., -8.));
        assert!(workspace.synced.is_none(), "old schematic-to-board sync provenance is no longer authoritative");
        assert_eq!(workspace.schematic.design(), &schematic);
    }

    #[test]
    fn opening_a_scene_resets_board_undo_even_for_an_identical_board() {
        let mut workspace = Workspace::default();
        let doc = cad_model::Document::default();
        workspace.board.checkpoint(workspace.pcb.clone());
        workspace.use_scene_board(&doc);
        assert_eq!(workspace.board.undo.len(), 1);
        workspace.reset_scene_board(&doc);
        assert!(workspace.board.undo.is_empty());
    }

    #[test]
    fn an_outline_only_edit_stays_dirty_until_the_scene_accepts_it() {
        let mut workspace = Workspace::default();
        let mut doc = cad_model::Document::default();
        assert_eq!(workspace.sync_board_with(|_| panic!("unchanged board")), Ok(None));
        workspace.pcb.thickness_mm = 2.;
        assert!(workspace.sync_board_with(|_| Err("projection failed".into())).is_err());
        assert!(workspace.board_dirty());

        // Reentering Electronics must not replace an edited board after an error.
        workspace.use_scene_board(&doc);
        assert_eq!(workspace.pcb.thickness_mm, 2.);
        let kernel = crate::test_engine::kernel();
        assert!(workspace.sync_board(&mut doc, &kernel).unwrap().is_some());
        assert!(!workspace.board_dirty());
        assert_eq!(crate::board::scene_board(&doc).unwrap().thickness_mm, 2.);
    }

    #[test]
    fn dragging_pad_to_pad_routes_the_board() {
        let ctx = egui::Context::default();
        let mut board = Pcb::rectangle(30., 20.);
        let net = board.net("trace");
        let mut a = cad_pcb::library::part("R_0805", "R1", [6., 10.], 0.).unwrap();
        let mut b = cad_pcb::library::part("R_0805", "R2", [18., 10.], 0.).unwrap();
        a.pads[1].net = net;
        b.pads[0].net = net;
        board.footprints.extend([a, b]);
        let mut editor = Editor::default();
        let mut synced = None;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000., 700.));
        let mut frame = |events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    editor.show(ctx, &mut board, false, &mut synced, &mut schematic::Editor::default());
                },
            )
        };
        frame(Vec::new());
        let output = frame(Vec::new());
        let rect = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == schematic::BG => Some(rect.rect),
                _ => None,
            })
            .unwrap();
        let scale = (rect.width() * 0.86 / 30.).min(rect.height() * 0.84 / 20.);
        let start = rect.center() + Vec2::new((6.95 - 15.) * scale, 0.);
        let end = rect.center() + Vec2::new((17.05 - 15.) * scale, 0.);
        let pointer = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(start), pointer(start, true)]);
        frame(vec![egui::Event::PointerMoved(end)]);
        frame(vec![pointer(end, false)]);
        assert_eq!(board.tracks.len(), 1);
        assert!(route::drc(&board).is_empty(), "{:?}", route::drc(&board));
    }

    #[test]
    fn parts_drag_to_a_new_place_without_leaving_the_route_tool() {
        let ctx = egui::Context::default();
        let mut board = Pcb::rectangle(30., 20.);
        let net = board.net("trace");
        let mut a = cad_pcb::library::part("R_0805", "R1", [6., 10.], 0.).unwrap();
        let mut b = cad_pcb::library::part("R_0805", "R2", [18., 10.], 0.).unwrap();
        a.pads[1].net = net;
        b.pads[0].net = net;
        board.footprints.extend([a, b]);
        let mut editor = Editor::default();
        assert!(editor.tool == Tool::Route);
        let mut synced = None;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000., 700.));
        let mut frame = |editor: &mut Editor, board: &mut Pcb, events| {
            ctx.run(
                egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
                |ctx| editor.show(ctx, board, false, &mut synced, &mut schematic::Editor::default()),
            )
        };
        frame(&mut editor, &mut board, Vec::new());
        let output = frame(&mut editor, &mut board, Vec::new());
        let rect = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == schematic::BG => Some(rect.rect),
                _ => None,
            })
            .unwrap();
        let scale = (rect.width() * 0.86 / 30.).min(rect.height() * 0.84 / 20.);
        // The middle of R1, between its pads.
        let start = rect.center() + Vec2::new((6. - 15.) * scale, 0.);
        let end = start + Vec2::new(5. * scale, 0.);
        let pointer = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut editor, &mut board, vec![egui::Event::PointerMoved(start), pointer(start, true)]);
        frame(&mut editor, &mut board, vec![egui::Event::PointerMoved(start + Vec2::new(2. * scale, 0.))]);
        frame(&mut editor, &mut board, vec![egui::Event::PointerMoved(end)]);
        frame(&mut editor, &mut board, vec![pointer(end, false)]);
        let at = board.footprints[0].at;
        assert!((at[0] - 11.).abs() < 0.15 && (at[1] - 10.).abs() < 0.15, "R1 moved to {at:?}");
        assert_eq!(board.footprints[1].at, [18., 10.], "only the dragged part moves");
        assert!(board.tracks.is_empty(), "a part drag doesn't route");
        assert_eq!(editor.undo.len(), 1, "one undo step");
        // A second drag later still moves it: parts stay movable.
        let again = end + Vec2::new(0., 3. * scale);
        frame(&mut editor, &mut board, vec![egui::Event::PointerMoved(end), pointer(end, true)]);
        frame(&mut editor, &mut board, vec![egui::Event::PointerMoved(end + Vec2::new(0., 1.5 * scale))]);
        frame(&mut editor, &mut board, vec![egui::Event::PointerMoved(again)]);
        frame(&mut editor, &mut board, vec![pointer(again, false)]);
        assert!((board.footprints[0].at[1] - 10.).abs() > 2.5, "moved again: {:?}", board.footprints[0].at);
        assert_eq!(editor.undo.len(), 2);
    }

    #[test]
    fn board_edits_and_3d_moves_keep_kicad_extras() {
        let mut pcb = Pcb::rectangle(30., 20.);
        for (reference, at) in [("R1", [6., 6.]), ("R2", [22., 14.])] {
            let mut part = cad_pcb::library::part("R_0805", reference, at, 0.).unwrap();
            part.pads[0].net = pcb.net("signal");
            pcb.footprints.push(part);
        }
        let zone = "(zone  (net 1)\r\n\t(layer \"B.Cu\"))";
        let silk = "(gr_text  \"Label\" (at 1  2) (layer \"F.SilkS\"))";
        let extra = "(future_item  (data \"Keep me\"))";
        let model = "(model  \"example.step\")";
        let text = cad_pcb::kicad::write(&pcb);
        let text = text.replacen("(at 6 -6 0)", &format!("(at 6 -6 0) {model}"), 1);
        let board = text.trim_end().strip_suffix(')').unwrap();
        let text = format!("{board}\n{zone}\n{silk}\n{extra}\n)\n");
        let mut doc = cad_model::Document::default();
        let kernel = crate::test_engine::kernel();
        crate::board::import(&mut doc, &kernel, &text, "test").unwrap();

        let mut workspace = Workspace::default();
        workspace.reset_scene_board(&doc);
        workspace.board.drop_part(&mut workspace.pcb, 0, [8., 6.]);
        workspace.board.tidy_wiring(&workspace.pcb);
        workspace.board.finish_tidy(&mut workspace.pcb);
        assert!(!workspace.pcb.tracks.is_empty());
        let recovery = workspace.pcb_recovery_contents().unwrap();
        for item in [zone, silk, extra, model] {
            assert!(recovery.contains(item), "{item}");
        }
        workspace.sync_board(&mut doc, &kernel).unwrap().unwrap();

        let (resistor, _) = crate::board::pieces(&doc)
            .into_iter()
            .find(|(id, _)| doc.body_info(*id).name.split(" · ").next() == Some("R1"))
            .unwrap();
        let motion = cad_model::Motion::translation([1., 0., 0.]);
        crate::board::move_part(&mut doc, &kernel, resistor, &motion).unwrap();
        let exported = crate::board::export_text(&doc).unwrap();
        for item in [zone, silk, extra, model] {
            assert!(exported.contains(item), "{item}\n{exported}");
        }
        let pcb = crate::board::scene_board(&doc).unwrap();
        assert_eq!(pcb.footprint("R1").unwrap().at, [9., 6.]);
        assert!(!pcb.tracks.is_empty());
    }

    fn crossing_board() -> Pcb {
        let mut board = Pcb::rectangle(30., 20.);
        let (one, two) = (board.net("one"), board.net("two"));
        let mut parts = [
            ("R1", [6., 6.]), ("R2", [22., 14.]), ("R3", [6., 14.]), ("R4", [22., 6.]),
        ]
        .map(|(name, at)| cad_pcb::library::part("R_0805", name, at, 0.).unwrap());
        parts[0].pads[1].net = one;
        parts[1].pads[0].net = one;
        parts[2].pads[1].net = two;
        parts[3].pads[0].net = two;
        let ends = |p: &cad_pcb::Footprint, i: usize| p.pad_position(&p.pads[i]);
        // Two straight tracks that cross: a short between the nets.
        let track = |net, a, b| cad_pcb::Track { side: Side::Top, start: a, end: b, width: 0.25, net };
        board.tracks = vec![
            track(one, ends(&parts[0], 1), ends(&parts[1], 0)),
            track(two, ends(&parts[2], 1), ends(&parts[3], 0)),
        ];
        board.footprints.extend(parts);
        board
    }

    #[test]
    fn tidy_wiring_reroutes_overlapping_tracks_as_one_undo_step() {
        let mut board = crossing_board();
        assert!(!route::drc(&board).is_empty(), "crossing tracks break the rules");
        let mut editor = Editor::default();
        let before = board.clone();
        editor.tidy_wiring(&board);
        editor.finish_tidy(&mut board);
        assert!(route::drc(&board).is_empty(), "{:?}", route::drc(&board));
        assert!(route::ratsnest(&board).is_empty(), "everything is connected");
        assert!(editor.status.starts_with("Routed 2 connections"), "{}", editor.status);
        assert_eq!(editor.undo.len(), 1);
        let routed = board.clone();
        editor.tidy_wiring(&board);
        editor.finish_tidy(&mut board);
        assert_eq!(board, routed);
        assert_eq!(editor.status, "The wiring is already tidy.");
        assert_eq!(editor.undo.len(), 1);
        editor.undo(&mut board, &mut None, &mut schematic::Editor::default());
        assert_eq!(board, before);
        assert!(editor.undo.is_empty());
    }

    #[test]
    fn an_edit_while_tidying_discards_the_result() {
        let mut board = crossing_board();
        let mut editor = Editor::default();
        editor.tidy_wiring(&board);
        assert!(editor.tidying.is_some());
        assert_eq!(editor.status, "Tidying wiring…");
        board.footprints[0].at[0] += 1.;
        let edited = board.clone();
        editor.finish_tidy(&mut board);
        assert!(editor.tidying.is_none());
        assert_eq!(board, edited);
        assert!(editor.undo.is_empty());
        assert_eq!(editor.status, "The board changed while tidying, so nothing was applied. Try again.");
    }

    #[test]
    fn undoing_an_edit_while_tidying_still_discards_the_result() {
        let mut board = crossing_board();
        let before = board.clone();
        let mut editor = Editor::default();
        editor.tidy_wiring(&board);
        editor.drop_part(&mut board, 0, [7., 6.]);
        editor.undo(&mut board, &mut None, &mut schematic::Editor::default());
        editor.finish_tidy(&mut board);
        assert_eq!(board, before);
        assert!(editor.undo.is_empty());
        assert_eq!(editor.status, TIDY_BOARD_CHANGED);
    }

    #[test]
    fn stopping_a_tidy_leaves_the_board_unchanged() {
        let mut board = crossing_board();
        let before = board.clone();
        let mut editor = Editor::default();
        editor.tidy_wiring(&board);
        editor.stop_tidy();
        editor.finish_tidy(&mut board);
        assert_eq!(board, before);
        assert!(editor.undo.is_empty());
        assert_eq!(editor.status, "Stopped tidying. The board is unchanged.");
        // And it can be run again afterwards.
        editor.tidy_wiring(&board);
        editor.finish_tidy(&mut board);
        assert!(editor.status.starts_with("Routed 2 connections"), "{}", editor.status);
        assert_eq!(editor.undo.len(), 1);
    }

    #[test]
    fn tidy_wiring_that_cannot_route_anything_says_so() {
        // Two pads of one net, each walled in by a ring of bare holes.
        let mut board = Pcb::rectangle(30., 20.);
        let net = board.net("trapped");
        for (reference, at) in [("R1", [8., 10.]), ("R2", [22., 10.])] {
            let mut part = cad_pcb::library::part("R_0805", reference, at, 0.).unwrap();
            part.pads[0].net = net;
            part.pads.truncate(1);
            let centre = part.pad_position(&part.pads[0]);
            part.pads.extend((0..12).map(|k| {
                let (s, c) = (k as f64 * std::f64::consts::TAU / 12.).sin_cos();
                let at = [centre[0] + 1.6 * c - part.at[0], centre[1] + 1.6 * s - part.at[1]];
                cad_pcb::Pad {
                    number: format!("H{k}"),
                    kind: PadKind::Hole,
                    shape: cad_pcb::PadShape::Circle,
                    at,
                    rotation_deg: 0.,
                    size: [1.2, 1.2],
                    drill: Some(1.2),
                    net: NetId(0),
                }
            }));
            board.footprints.push(part);
        }
        assert_eq!(route::ratsnest(&board).len(), 1);
        let before = board.clone();
        let mut editor = Editor::default();
        editor.tidy_wiring(&board);
        editor.finish_tidy(&mut board);
        assert_eq!(board, before);
        assert!(editor.undo.is_empty());
        assert!(editor.status.contains("Couldn't fit"), "{}", editor.status);
    }

    /// A workspace whose board was just sent from the example schematic.
    fn sent_example() -> Workspace {
        let design = cad_sch::decode(include_str!("../../../examples/usb-led-board.cassch")).unwrap();
        let mut workspace = Workspace::default();
        *workspace.schematic.design_mut() = design.clone();
        workspace.pcb = Pcb::rectangle(70., 55.);
        design.update_board_from(&mut workspace.pcb, None).unwrap();
        workspace.synced = Some(design);
        workspace.tab = Some(Tab::Board);
        workspace
    }

    fn stale(workspace: &Workspace) -> bool {
        workspace.synced.as_ref().is_none_or(|previous| {
            previous != workspace.schematic.design() || !previous.matches_board(&workspace.pcb)
        })
    }

    #[test]
    fn removing_a_schematic_part_leaves_it_off_the_board_until_put_back() {
        let mut workspace = sent_example();
        let count = workspace.pcb.footprints.len();
        let index = workspace.pcb.footprints.iter().position(|f| f.pads.iter().any(|p| p.net != NetId(0))).unwrap();
        let reference = workspace.pcb.footprints[index].reference.clone();
        workspace.board.remove_part(&mut workspace.pcb, index, &mut workspace.synced, &mut workspace.schematic);
        assert!(workspace.pcb.footprint(&reference).is_none());
        assert_eq!(workspace.pcb.footprints.len(), count - 1);
        let symbol = |w: &Workspace| w.schematic.design().symbols.iter().find(|s| s.reference == reference).unwrap().clone();
        assert!(symbol(&workspace).off_board, "still in the schematic, left off the board");
        assert!(!stale(&workspace), "the board doesn't ask to be sent again");
        assert!(workspace.board.status.contains("stays in the schematic"), "{}", workspace.board.status);
        assert_eq!(workspace.board.undo.len(), 1);
        // Sending the schematic to the board again doesn't put it back.
        let design = workspace.schematic.design().clone();
        design.update_board_from(&mut workspace.pcb, workspace.synced.as_ref()).unwrap();
        assert!(workspace.pcb.footprint(&reference).is_none());

        // ⌘Z brings it back, on the board and in the schematic.
        workspace.edit_command(7);
        assert!(workspace.pcb.footprint(&reference).is_some());
        assert_eq!(workspace.pcb.footprints.len(), count);
        assert!(!symbol(&workspace).off_board);
        assert!(!stale(&workspace));

        // Take it off again, then Put back from the list.
        let index = workspace.pcb.footprints.iter().position(|f| f.reference == reference).unwrap();
        workspace.board.remove_part(&mut workspace.pcb, index, &mut workspace.synced, &mut workspace.schematic);
        workspace.board.put_back = Some(reference.clone());
        workspace.apply_board_requests();
        assert!(workspace.pcb.footprint(&reference).is_some(), "{}", workspace.board.status);
        assert!(!symbol(&workspace).off_board);
        assert!(!stale(&workspace));
        assert!(workspace.board.status.starts_with(&format!("Put {reference} back")), "{}", workspace.board.status);
        // Undoing the put-back leaves it off again.
        workspace.edit_command(7);
        assert!(workspace.pcb.footprint(&reference).is_none());
        assert!(symbol(&workspace).off_board);
        assert!(!stale(&workspace));
    }

    #[test]
    fn schematic_undo_and_redo_keep_the_board_decision() {
        let mut workspace = sent_example();
        let index = 0;
        let reference = workspace.pcb.footprints[index].reference.clone();
        let toggle_auto_colour = |workspace: &mut Workspace| {
            let ctx = egui::Context::default();
            let key = egui::Event::Key {
                key: egui::Key::C,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            let _ = ctx.run(egui::RawInput { events: vec![key], ..Default::default() }, |ctx| {
                workspace.schematic.show(ctx, None);
            });
        };
        let auto_colour = |w: &Workspace| w.schematic.design().auto_colour;
        let flag = |w: &Workspace| off_board_flag(w.schematic.design(), &reference);
        let initial_colour = auto_colour(&workspace);

        // Leave a schematic edit in each stack before removing the part.
        workspace.tab = Some(Tab::Schematic);
        toggle_auto_colour(&mut workspace);
        toggle_auto_colour(&mut workspace);
        workspace.edit_command(7);
        assert_ne!(auto_colour(&workspace), initial_colour);

        workspace.tab = Some(Tab::Board);
        workspace.board.remove_part(&mut workspace.pcb, index, &mut workspace.synced, &mut workspace.schematic);
        assert_eq!(flag(&workspace), Some(true));
        assert!(workspace.pcb.footprint(&reference).is_none());

        workspace.tab = Some(Tab::Schematic);
        workspace.edit_command(8);
        assert_eq!(auto_colour(&workspace), initial_colour);
        assert_eq!(flag(&workspace), Some(true));
        workspace.edit_command(7);
        workspace.edit_command(7);
        assert_eq!(auto_colour(&workspace), initial_colour);
        assert_eq!(flag(&workspace), Some(true));

        workspace.edit_command(8);
        assert_ne!(auto_colour(&workspace), initial_colour);
        toggle_auto_colour(&mut workspace);
        assert_eq!(auto_colour(&workspace), initial_colour);
        workspace.edit_command(7);
        assert_ne!(auto_colour(&workspace), initial_colour);
        assert_eq!(flag(&workspace), Some(true));
        assert!(workspace.pcb.footprint(&reference).is_none());

        workspace.tab = Some(Tab::Board);
        workspace.edit_command(7);
        assert!(workspace.pcb.footprint(&reference).is_some());
        assert_eq!(flag(&workspace), Some(false));
        workspace.tab = Some(Tab::Schematic);
        workspace.edit_command(7);
        assert_eq!(auto_colour(&workspace), initial_colour);
        assert_eq!(flag(&workspace), Some(false));
        workspace.edit_command(8);
        assert_ne!(auto_colour(&workspace), initial_colour);
        assert_eq!(flag(&workspace), Some(false));
        workspace.edit_command(8);
        assert_eq!(auto_colour(&workspace), initial_colour);
        assert_eq!(flag(&workspace), Some(false));
    }

    #[test]
    fn undoing_a_removal_keeps_an_earlier_untick() {
        let mut workspace = sent_example();
        let index = 0;
        let reference = workspace.pcb.footprints[index].reference.clone();
        let before = workspace.pcb.clone();
        let synced = workspace.synced.clone();
        workspace.schematic.design_mut().set_off_board(&reference, true);

        workspace.board.remove_part(&mut workspace.pcb, index, &mut workspace.synced, &mut workspace.schematic);
        assert!(workspace.pcb.footprint(&reference).is_none());
        workspace.edit_command(7);
        assert_eq!(workspace.pcb, before);
        assert_eq!(off_board_flag(workspace.schematic.design(), &reference), Some(true));
        assert_eq!(workspace.synced, synced);
    }

    #[test]
    fn undoing_a_put_back_restores_either_prior_flag() {
        for was_off in [false, true] {
            let mut workspace = sent_example();
            let index = 0;
            let reference = workspace.pcb.footprints[index].reference.clone();
            workspace.board.remove_part(&mut workspace.pcb, index, &mut workspace.synced, &mut workspace.schematic);
            // The schematic can be changed before a pending Put back is applied.
            workspace.schematic.design_mut().set_off_board(&reference, was_off);
            let synced = workspace.synced.clone();
            workspace.board.put_back = Some(reference.clone());
            workspace.apply_board_requests();
            assert_eq!(off_board_flag(workspace.schematic.design(), &reference), Some(false));
            assert!(workspace.pcb.footprint(&reference).is_some());

            workspace.edit_command(7);
            assert_eq!(off_board_flag(workspace.schematic.design(), &reference), Some(was_off));
            assert!(workspace.pcb.footprint(&reference).is_none());
            assert_eq!(workspace.synced, synced);
        }
    }

    #[test]
    fn a_part_moved_in_3d_doesnt_make_the_schematic_look_unsent() {
        let kernel = crate::test_engine::kernel();
        let mut workspace = sent_example();
        workspace.scene_board_snapshot = workspace.pcb.clone();
        assert!(!stale(&workspace));
        workspace.board.tidy_wiring(&workspace.pcb);
        // In 3D, one part slides along the board: the scene's board file changes.
        let mut moved = workspace.pcb.clone();
        moved.footprints[0].at[0] += 3.;
        let mut doc = cad_model::Document::default();
        crate::board::import(&mut doc, &kernel, &cad_pcb::kicad::write(&moved), "scene").unwrap();
        let scene = crate::board::scene_board(&doc).unwrap();
        workspace.use_scene_board(&doc);
        assert_eq!(workspace.pcb, scene, "the Board tab shows the new place");
        assert!(workspace.board.tidying.is_none());
        assert_eq!(workspace.board.status, TIDY_BOARD_CHANGED);
        assert!(workspace.synced.is_some());
        assert!(!stale(&workspace), "still up to date with the schematic");
        // A board that lost a schematic part does need sending again.
        let mut fewer = scene.clone();
        fewer.footprints.remove(0);
        let mut doc = cad_model::Document::default();
        crate::board::import(&mut doc, &kernel, &cad_pcb::kicad::write(&fewer), "scene").unwrap();
        workspace.use_scene_board(&doc);
        assert!(workspace.synced.is_none());
        assert!(stale(&workspace));
    }

    #[test]
    fn a_board_only_part_just_comes_off() {
        let mut workspace = sent_example();
        let before = workspace.schematic.design().clone();
        let hole = cad_pcb::library::part("MountingHole_M3", "H1", [3., 3.], 0.).unwrap();
        workspace.pcb.footprints.push(hole);
        let index = workspace.pcb.footprints.len() - 1;
        workspace.board.remove_part(&mut workspace.pcb, index, &mut workspace.synced, &mut workspace.schematic);
        assert!(workspace.pcb.footprint("H1").is_none());
        assert_eq!(workspace.schematic.design(), &before, "the schematic is untouched");
        assert!(!workspace.board.status.contains("schematic"), "{}", workspace.board.status);
        workspace.edit_command(7);
        assert!(workspace.pcb.footprint("H1").is_some());
    }

    #[test]
    fn removing_a_part_clears_only_the_tracks_that_led_to_it() {
        let mut board = Pcb::rectangle(40., 20.);
        let net = board.net("trace");
        let mut parts = [("R1", [6., 10.]), ("R2", [20., 10.]), ("R3", [34., 10.])]
            .map(|(name, at)| cad_pcb::library::part("R_0805", name, at, 0.).unwrap());
        parts[0].pads[1].net = net;
        parts[1].pads[0].net = net;
        parts[1].pads[1].net = net;
        parts[2].pads[0].net = net;
        board.footprints.extend(parts);
        let pad = |b: &Pcb, r: &str, i: usize| {
            let f = b.footprint(r).unwrap();
            f.pad_position(&f.pads[i])
        };
        let track = |a: Xy, b: Xy| cad_pcb::Track { side: Side::Top, start: a, end: b, width: 0.25, net };
        let (r1, r2a, r2b, r3) = (pad(&board, "R1", 1), pad(&board, "R2", 0), pad(&board, "R2", 1), pad(&board, "R3", 0));
        let bend = [r1[0] + 4., 14.];
        board.tracks = vec![
            track(r1, bend),              // R1 → bend
            track(bend, [r2a[0], 14.]),   // bend → above R2
            track([r2a[0], 14.], r2a),    // down into R2
            track(r2b, r3),               // R2 → R3, straight
            // Tees into the middle of R2 → R3 and runs to a via.
            track([(r2b[0] + r3[0]) / 2., r2b[1]], [(r2b[0] + r3[0]) / 2., 4.]),
        ];
        board.vias.push(cad_pcb::Via { at: [(r2b[0] + r3[0]) / 2., 4.], diameter: 0.6, drill: 0.3, net });
        let mut editor = Editor::default();
        let index = board.footprints.iter().position(|f| f.reference == "R1").unwrap();
        editor.remove_part(&mut board, index, &mut None, &mut schematic::Editor::default());
        assert!(board.footprint("R1").is_none());
        // The three-piece run to R1 goes; R2 → R3 and its tee to the via stay.
        assert_eq!(board.tracks.len(), 2, "{:?}", board.tracks);
        assert!(board.tracks.iter().any(|t| t.start == r2b && t.end == r3));
        assert_eq!(board.vias.len(), 1);
        assert!(editor.status.contains("Cleared 3 tracks"), "{}", editor.status);
    }

    #[test]
    fn removing_a_part_keeps_a_tee_that_joins_the_other_parts() {
        // R1, R2 and R3 share a net. One straight track runs R1 → R2, and R3's
        // track tees into the middle of it (as Tidy wiring and routing from
        // copper both make).
        let mut board = Pcb::rectangle(40., 30.);
        let net = board.net("trace");
        let mut parts = [("R1", [6., 10.], 0.), ("R2", [34., 10.], 0.), ("R3", [20., 24.], 90.)]
            .map(|(name, at, turn)| cad_pcb::library::part("R_0805", name, at, turn).unwrap());
        parts[0].pads[1].net = net;
        parts[1].pads[0].net = net;
        parts[2].pads[0].net = net;
        board.footprints.extend(parts);
        let pad = |b: &Pcb, r: &str, i: usize| {
            let f = b.footprint(r).unwrap();
            f.pad_position(&f.pads[i])
        };
        let track = |a: Xy, b: Xy| cad_pcb::Track { side: Side::Top, start: a, end: b, width: 0.25, net };
        let (r1, r2, r3) = (pad(&board, "R1", 1), pad(&board, "R2", 0), pad(&board, "R3", 0));
        let tee = [r3[0], r1[1]];
        board.tracks = vec![track(r1, r2), track(r3, tee)];
        assert!(route::ratsnest(&board).is_empty());
        let mut editor = Editor::default();
        let index = board.footprints.iter().position(|f| f.reference == "R1").unwrap();
        editor.remove_part(&mut board, index, &mut None, &mut schematic::Editor::default());
        // R2 and R3 are still joined: only the run from the tee to R1 went.
        assert!(route::ratsnest(&board).is_empty(), "{:?}", board.tracks);
        assert!(route::drc(&board).is_empty(), "{:?}", route::drc(&board));
        assert_eq!(board.tracks.len(), 2, "{:?}", board.tracks);
        assert!(board.tracks.iter().any(|t| distance(t.start, tee) < 1e-9 && t.end == r2), "{:?}", board.tracks);
        assert!(editor.status.contains("Cleared 1 tracks"), "{}", editor.status);
        // Undo brings the whole track back.
        let mut synced = None;
        editor.undo(&mut board, &mut synced, &mut schematic::Editor::default());
        assert_eq!(board.tracks, vec![track(r1, r2), track(r3, tee)]);
    }

    #[test]
    fn removing_a_part_keeps_tracks_that_end_off_centre_on_a_pad() {
        // A ground track ends near the edge of a pin header's pad, not at its
        // middle, as tracks in imported boards often do.
        let mut board = Pcb::rectangle(40., 20.);
        let net = board.net("GND");
        let mut parts = [("R_0805", "R1", [6., 10.]), ("R_0805", "R2", [20., 10.]), ("PinHeader_1x04", "J1", [34., 6.])]
            .map(|(name, reference, at)| cad_pcb::library::part(name, reference, at, 0.).unwrap());
        parts[0].pads[1].net = net;
        parts[1].pads[0].net = net;
        parts[1].pads[1].net = net;
        parts[2].pads[0].net = net;
        board.footprints.extend(parts);
        let pad = |b: &Pcb, r: &str, i: usize| {
            let f = b.footprint(r).unwrap();
            f.pad_position(&f.pads[i])
        };
        let track = |a: Xy, b: Xy| cad_pcb::Track { side: Side::Top, start: a, end: b, width: 0.25, net };
        let (r1, r2a, r2b, j1) = (pad(&board, "R1", 1), pad(&board, "R2", 0), pad(&board, "R2", 1), pad(&board, "J1", 0));
        let size = board.footprint("J1").unwrap().pads[0].size;
        // On the pad, but further from its middle than half its short side.
        let edge = [j1[0] - 0.45 * size[0], j1[1] + 0.45 * size[1]];
        let corner = [r2b[0], edge[1]];
        board.tracks = vec![track(r1, r2a), track(r2b, corner), track(corner, edge)];
        let mut editor = Editor::default();
        let index = board.footprints.iter().position(|f| f.reference == "R1").unwrap();
        editor.remove_part(&mut board, index, &mut None, &mut schematic::Editor::default());
        assert_eq!(board.tracks, vec![track(r2b, corner), track(corner, edge)], "R2 → J1 stays");
    }

    #[test]
    fn backspace_and_the_right_click_menu_take_a_part_off() {
        let ctx = egui::Context::default();
        let mut board = Pcb::rectangle(30., 20.);
        board.footprints.extend([
            cad_pcb::library::part("R_0805", "R1", [6., 10.], 0.).unwrap(),
            cad_pcb::library::part("R_0805", "R2", [18., 10.], 0.).unwrap(),
        ]);
        let mut editor = Editor::default();
        let mut synced = None;
        let mut schematic = schematic::Editor::default();
        for at in [[6, 10], [18, 10]] {
            schematic.design_mut().place("R_0805", at).unwrap();
        }
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000., 700.));
        let mut frame = |editor: &mut Editor, board: &mut Pcb, events| {
            ctx.run(
                egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
                |ctx| editor.show(ctx, board, false, &mut synced, &mut schematic),
            )
        };
        frame(&mut editor, &mut board, Vec::new());
        let output = frame(&mut editor, &mut board, Vec::new());
        let rect = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == schematic::BG => Some(rect.rect),
                _ => None,
            })
            .unwrap();
        let scale = (rect.width() * 0.86 / 30.).min(rect.height() * 0.84 / 20.);
        let at = |x: f32| rect.center() + Vec2::new((x - 15.) * scale, 0.);
        let click = |pos, button| {
            [true, false].map(|pressed| egui::Event::PointerButton { pos, pressed, button, modifiers: egui::Modifiers::NONE })
        };
        // Right-click R2 selects it; Backspace removes it.
        let mut events = vec![egui::Event::PointerMoved(at(18.))];
        events.extend(click(at(18.), egui::PointerButton::Secondary));
        frame(&mut editor, &mut board, events);
        assert_eq!(editor.selected.map(|i| board.footprints[i].reference.clone()), Some("R2".into()));
        frame(&mut editor, &mut board, Vec::new());
        let key = egui::Event::Key { key: egui::Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        frame(&mut editor, &mut board, vec![key]);
        assert!(board.footprint("R2").is_none());
        assert!(board.footprint("R1").is_some());
        assert_eq!(off_board_flag(schematic.design(), "R2"), Some(true));
        assert_eq!(editor.undo.len(), 1);
    }

    #[test]
    fn inspect_net_highlights_assigned_copper_without_changing_the_board() {
        let ctx = egui::Context::default();
        let mut board = Pcb::rectangle(40., 30.);
        let signal = board.net("PUMP_ENABLE");
        let other = board.net("OTHER");
        let mut a = cad_pcb::library::part("R_0805", "R1", [6., 10.], 0.).unwrap();
        let mut b = cad_pcb::library::part("R_0805", "R2", [30., 12.], 0.).unwrap();
        b.side = Side::Bottom;
        a.pads[1].net = signal;
        b.pads[0].net = signal;
        let first_pad = a.pad_position(&a.pads[1]);
        let unassigned = a.pad_position(&a.pads[0]);
        let peer_pad = b.pad_position(&b.pads[0]);
        board.footprints.extend([a, b]);
        let top = cad_pcb::Track { side: Side::Top, start: first_pad, end: [12., 10.], width: 0.3, net: signal };
        let bottom = cad_pcb::Track { side: Side::Bottom, start: [20., 12.], end: peer_pad, width: 0.3, net: signal };
        let unrelated = cad_pcb::Track { side: Side::Top, start: [4., 22.], end: [11., 22.], width: 0.3, net: other };
        board.tracks.extend([top, bottom, unrelated]);
        board.vias.extend([
            cad_pcb::Via { at: [16., 10.], diameter: 0.6, drill: 0.3, net: signal },
            cad_pcb::Via { at: [15., 22.], diameter: 0.6, drill: 0.3, net: other },
        ]);
        let before = board.clone();
        let mut editor = Editor { selected: Some(0), ..Editor::default() };
        let mut synced = None;
        let frame = |editor: &mut Editor, board: &mut Pcb, synced: &mut Option<Schematic>, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1400., 900.))),
                    events, ..Default::default()
                },
                |ctx| editor.show(ctx, board, false, synced, &mut schematic::Editor::default()),
            )
        };
        fn find<T>(shape: &egui::Shape, predicate: &impl Fn(&egui::Shape) -> Option<T>) -> Option<T> {
            predicate(shape).or_else(|| match shape {
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, predicate)),
                _ => None,
            })
        }
        fn button(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
            output.shapes.iter().find_map(|s| find(&s.shape, &|shape| match shape {
                egui::Shape::Text(text) if text.galley.job.text == label => Some(text.pos + text.galley.size() / 2.),
                _ => None,
            })).unwrap_or_else(|| panic!("Missing {label}"))
        }
        fn screen(output: &egui::FullOutput, at: Xy) -> egui::Pos2 {
            let rect = output.shapes.iter().find_map(|s| find(&s.shape, &|shape| match shape {
                egui::Shape::Rect(r) if r.fill == schematic::BG => Some(r.rect),
                _ => None,
            })).unwrap();
            let scale = (rect.width() * 0.86 / 40.).min(rect.height() * 0.84 / 30.);
            rect.center() + Vec2::new((at[0] - 20.) as f32, (15. - at[1]) as f32) * scale
        }
        fn track_stroke(output: &egui::FullOutput, track: cad_pcb::Track, color: Color32) -> bool {
            let points = [screen(output, track.start), screen(output, track.end)];
            output.shapes.iter().any(|s| find(&s.shape, &|shape| match shape {
                egui::Shape::LineSegment { points: drawn, stroke } if stroke.color == color
                    && drawn[0].distance(points[0]) < 0.01 && drawn[1].distance(points[1]) < 0.01 => Some(()),
                _ => None,
            }).is_some())
        }
        fn via_ring(output: &egui::FullOutput, at: Xy) -> bool {
            let center = screen(output, at);
            output.shapes.iter().any(|s| find(&s.shape, &|shape| match shape {
                egui::Shape::Circle(c) if c.stroke.color == NET_HALO && c.center.distance(center) < 0.01 => Some(()),
                _ => None,
            }).is_some())
        }
        fn pad_outline(output: &egui::FullOutput, at: Xy, color: Color32) -> bool {
            let center = screen(output, at);
            output.shapes.iter().any(|s| find(&s.shape, &|shape| match shape {
                egui::Shape::Path(p) if p.closed && p.stroke.color == color
                    && !p.points.is_empty() && egui::Rect::from_points(&p.points).center().distance(center) < 0.01 => Some(()),
                _ => None,
            }).is_some())
        }
        let click = |editor: &mut Editor, board: &mut Pcb, synced: &mut Option<Schematic>, pos| {
            let press = |pressed| egui::Event::PointerButton {
                pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
            };
            frame(editor, board, synced, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(editor, board, synced, vec![press(false)])
        };
        let toolbar = |editor: &mut Editor, board: &mut Pcb, synced: &mut Option<Schematic>, label| {
            let output = frame(editor, board, synced, vec![]);
            click(editor, board, synced, button(&output, label))
        };
        let copper = |editor: &mut Editor, board: &mut Pcb, synced: &mut Option<Schematic>, at| {
            let output = frame(editor, board, synced, vec![]);
            click(editor, board, synced, screen(&output, at))
        };

        frame(&mut editor, &mut board, &mut synced, vec![]);
        toolbar(&mut editor, &mut board, &mut synced, "Inspect net");
        assert!(editor.tool == Tool::InspectNet);
        let traced = copper(&mut editor, &mut board, &mut synced, first_pad);
        assert_eq!(editor.highlighted_net.as_ref().unwrap().id, signal);
        assert!(track_stroke(&traced, top, NET_HALO) && track_stroke(&traced, top, TOP));
        assert!(track_stroke(&traced, bottom, net_halo(false)) && track_stroke(&traced, bottom, OTHER));
        assert!(!track_stroke(&traced, unrelated, NET_HALO));
        assert!(track_stroke(&traced, unrelated, TOP));
        assert!(via_ring(&traced, [16., 10.]) && !via_ring(&traced, [15., 22.]));
        assert!(pad_outline(&traced, first_pad, NET_HALO));
        assert!(pad_outline(&traced, peer_pad, net_halo(false)));
        assert!(!pad_outline(&traced, unassigned, NET_HALO));
        let summary = frame(&mut editor, &mut board, &mut synced, vec![]);
        button(&summary, "Highlighted: PUMP_ENABLE");
        button(&summary, "2 pads · 2 tracks · 1 via");
        let links = route::ratsnest(&board);
        let count = links.iter().filter(|l| l.net == signal).count();
        button(&summary, &format!("{count} remaining airwire link{} (not an electrical pass)", if count == 1 { "" } else { "s" }));
        assert!(count > 0);
        for link in links {
            let (a, b) = (screen(&traced, link.start), screen(&traced, link.end));
            let steps = (a.distance(b) / 9.).ceil().clamp(1., 250.) as usize;
            let end = a.lerp(b, 1. / steps as f32);
            let color = if link.net == signal { NET_HALO } else { Color32::from_rgb(188, 173, 100) };
            assert!(traced.shapes.iter().any(|s| find(&s.shape, &|shape| match shape {
                egui::Shape::LineSegment { points, stroke } if stroke.color == color
                    && points[0].distance(a) < 0.01 && points[1].distance(end) < 0.01 => Some(()),
                _ => None,
            }).is_some()), "airwire keeps its dashed shape and correct colour");
        }

        // Layer and tool changes preserve the read-only trace unless cleared.
        let switched = toolbar(&mut editor, &mut board, &mut synced, "Bottom");
        assert_eq!(editor.side, Side::Bottom);
        assert!(track_stroke(&switched, bottom, NET_HALO));
        assert!(track_stroke(&switched, top, net_halo(false)));
        toolbar(&mut editor, &mut board, &mut synced, "Move part");
        assert_eq!(editor.highlighted_net.as_ref().unwrap().id, signal);
        toolbar(&mut editor, &mut board, &mut synced, "Inspect net");
        copper(&mut editor, &mut board, &mut synced, [25., 12.]);
        assert_eq!(editor.highlighted_net.as_ref().unwrap().id, signal);
        // A via on either layer can select another actual assigned net.
        let traced = copper(&mut editor, &mut board, &mut synced, [15., 22.]);
        assert_eq!(editor.highlighted_net.as_ref().unwrap().id, other);
        assert!(via_ring(&traced, [15., 22.]) && !via_ring(&traced, [16., 10.]));
        toolbar(&mut editor, &mut board, &mut synced, "Top");
        copper(&mut editor, &mut board, &mut synced, [8., 22.]);
        assert_eq!(editor.highlighted_net.as_ref().unwrap().id, other);
        copper(&mut editor, &mut board, &mut synced, unassigned);
        assert!(editor.highlighted_net.is_none());
        assert_eq!(editor.selected, Some(0));
        assert!(editor.anchor.is_none() && editor.moving.is_none() && editor.undo.is_empty());
        assert_eq!(board, before);

        // Both explicit clear and Escape work, without entering route mode.
        copper(&mut editor, &mut board, &mut synced, first_pad);
        toolbar(&mut editor, &mut board, &mut synced, "Clear highlight");
        assert!(editor.highlighted_net.is_none());
        copper(&mut editor, &mut board, &mut synced, first_pad);
        frame(&mut editor, &mut board, &mut synced, vec![egui::Event::Key {
            key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE,
        }]);
        assert!(editor.highlighted_net.is_none());
        assert_eq!(board, before);
        assert!(editor.undo.is_empty() && editor.anchor.is_none());

        // A changed assignment invalidates a focused group even when net
        // number and name remain unchanged.
        copper(&mut editor, &mut board, &mut synced, first_pad);
        board.footprints[1].pads[0].net = other;
        editor.checks = None;
        frame(&mut editor, &mut board, &mut synced, vec![]);
        assert!(editor.highlighted_net.is_none());
        // A board undo invalidates a trace, even if the restored board has
        // an identically named net (it may have different members).
        editor.checkpoint(before.clone());
        copper(&mut editor, &mut board, &mut synced, first_pad);
        assert!(editor.highlighted_net.is_some());
        toolbar(&mut editor, &mut board, &mut synced, "Undo");
        assert_eq!(board, before);
        assert!(editor.highlighted_net.is_none() && editor.undo.is_empty());
    }

    #[test]
    fn via_tool_switches_layer_and_keeps_the_route_net() {
        let mut pcb = Pcb::rectangle(20., 20.);
        let net = pcb.net("signal");
        let mut editor = Editor::default();
        assert!(editor.commit_route(&mut pcb, Anchor { at: [3., 3.], net }, [8., 8.], true));
        assert_eq!(editor.side, Side::Bottom);
        assert_eq!(pcb.vias.len(), 1);
        assert_eq!(editor.anchor.unwrap().net, net);
        let before = pcb.clone();
        assert!(!editor.commit_route(&mut pcb, editor.anchor.unwrap(), [0., 0.], false));
        assert_eq!(pcb, before);
        assert!(route::drc(&pcb).is_empty());
    }

    #[test]
    fn show_in_3d_grows_the_board_for_big_parts_and_leaves_for_3d() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace {
            tab: Some(Tab::Schematic),
            ..Workspace::default()
        };
        let design = workspace.schematic.design_mut();
        design.place("LRS-200-12", [0, 0]).unwrap();
        design.place("ESP32_DevKitC", [40, 0]).unwrap();
        design.symbols[0].purpose = "12 V supply".into();
        let frame = |workspace: &mut Workspace, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1400., 800.))),
                    events,
                    ..Default::default()
                },
                |ctx| workspace.show(ctx, None),
            )
        };
        frame(&mut workspace, Vec::new());
        let output = frame(&mut workspace, Vec::new());
        let button = output
            .shapes
            .iter()
            .find_map(|s| text_position(&s.shape, "Show in 3D"))
            .expect("a Show in 3D button");
        let press = |pressed| egui::Event::PointerButton {
            pos: button,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut workspace, vec![egui::Event::PointerMoved(button), press(true)]);
        frame(&mut workspace, vec![press(false)]);
        assert_eq!(workspace.tab, None, "off to the 3D view");
        assert!(workspace.status.contains("grew"), "{}", workspace.status);
        assert_eq!(workspace.pcb.footprints.len(), 2);
        assert_eq!(workspace.pcb.footprint("PS1").unwrap().purpose, "12 V supply");
        assert!(workspace.board_dirty(), "so leaving builds the board in 3D");
    }

    #[test]
    fn tidy_is_one_undo_step_and_the_board_shows_what_parts_are_for() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace { tab: Some(Tab::Board), ..Workspace::default() };
        let design = workspace.schematic.design_mut();
        for (part, at) in [("R_0805", [0, 0]), ("R_0805", [20, 0]), ("LED_0805", [40, 0])] {
            design.place(part, at).unwrap();
        }
        design.symbols[2].purpose = "Developer pump light".into();
        let design = workspace.schematic.design().clone();
        design.update_board_from(&mut workspace.pcb, None).unwrap();
        workspace.synced = Some(design);
        // Scatter them, then tidy.
        for (k, part) in workspace.pcb.footprints.iter_mut().enumerate() {
            part.at = [8. + 20. * k as f64, 45. - 15. * k as f64];
        }
        let scattered = workspace.pcb.clone();
        workspace.board.tidy(&mut workspace.pcb, cad_sch::Spacing::Compact);
        assert_ne!(workspace.pcb, scattered);
        assert_eq!(workspace.board.undo.len(), 1);
        assert_eq!(workspace.board.undo[0].board, scattered);
        assert!(workspace.board.status.starts_with("Packed 3 parts"), "{}", workspace.board.status);
        workspace.board.tidy(&mut workspace.pcb, cad_sch::Spacing::Compact);
        assert_eq!(workspace.board.undo.len(), 1, "already tidy adds no step");
        assert_eq!(workspace.board.status, "Already tidy.");

        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1400., 800.))),
                ..Default::default()
            },
            |ctx| workspace.show(ctx, None),
        );
        fn has(shape: &egui::Shape, label: &str) -> bool {
            match shape {
                egui::Shape::Text(text) => text.galley.job.text == label,
                egui::Shape::Vec(shapes) => shapes.iter().any(|s| has(s, label)),
                _ => false,
            }
        }
        assert!(output.shapes.iter().any(|s| has(&s.shape, "Developer pump light")));
        assert!(output.shapes.iter().any(|s| has(&s.shape, "Tidy")));
    }
}
