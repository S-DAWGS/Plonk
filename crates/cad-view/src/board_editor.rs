//! A top-down PCB workspace. Its board can be moved into Document storage at
//! integration; the editor accepts a borrowed Pcb and keeps only UI state.
use crate::schematic::{self, Canvas, AMBER, INK, MINT};
use cad_pcb::{NetId, PadKind, Pcb, Side, Xy};
use cad_sch::{fab, route, Schematic};
use egui::{Color32, Sense, Stroke, Vec2};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const TOP: Color32 = Color32::from_rgb(243, 119, 104);
const BOTTOM: Color32 = Color32::from_rgb(111, 160, 245);
const OTHER: Color32 = Color32::from_rgb(66, 78, 97);
const NET_HALO: Color32 = Color32::from_rgb(222, 132, 255);

fn net_halo(active: bool) -> Color32 {
    if active { NET_HALO } else { NET_HALO.gamma_multiply(0.5) }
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

    /// Edit menu commands (Undo, Redo, Duplicate) for the schematic.
    pub(crate) fn edit_command(&mut self, tag: i32) {
        if self.tab == Some(Tab::Schematic) {
            self.schematic.edit_command(tag);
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
            self.replace_board(pcb);
        }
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
        if self.pcb == pcb && self.scene_board_snapshot == pcb {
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

    /// The window title in Electronics: the schematic you're working on.
    pub(crate) fn title(&self) -> String {
        self.schematic.title()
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

    pub(crate) fn preserve_on_exit(&self, files: &crate::files::Files, board: Option<String>) {
        for (extension, contents) in [
            ("cassch", self.schematic.recovery_contents()),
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
                self.board.show(ctx, &mut self.pcb, stale, &mut self.synced);
            }
            None => ctx.request_repaint(),
        }
        self.tester.show(ctx);
    }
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
    /// The last DRC issue explicitly located (not an edit of the board).
    focused_issue: Option<route::Issue>,
    highlighted_net: Option<NetFocus>,
    locate_pending: bool,
    lcsc: BTreeMap<String, String>,
    size: Xy,
    adding: String,
    search: String,
}

struct Undo {
    board: Pcb,
    prior_sync: Option<Option<Schematic>>,
}

struct Checks {
    issues: Vec<route::Issue>,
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
            focused_issue: None,
            highlighted_net: None,
            locate_pending: false,
            lcsc: BTreeMap::new(),
            size: [70., 55.],
            adding: "MountingHole_M3".into(),
            search: String::new(),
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

    fn checkpoint(&mut self, before: Pcb) {
        self.push_undo(Undo {
            board: before,
            prior_sync: None,
        });
    }

    fn checkpoint_with_sync(&mut self, before: Pcb, previous: Option<Schematic>) {
        self.push_undo(Undo {
            board: before,
            prior_sync: Some(previous),
        });
    }

    fn push_undo(&mut self, undo: Undo) {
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
        self.focused_issue = None;
        self.highlighted_net = None;
        self.locate_pending = false;
    }

    fn show(
        &mut self,
        ctx: &egui::Context,
        pcb: &mut Pcb,
        stale: bool,
        synced: &mut Option<Schematic>,
    ) {
        let issue_count = self
            .checks
            .get_or_insert_with(|| Checks {
                issues: route::drc(pcb),
                links: route::ratsnest(pcb),
                outline: route::outline(pcb).unwrap_or_default(),
            })
            .issues
            .len();
        if self.focused_issue.as_ref().is_some_and(|issue| {
            !self.checks.as_ref().unwrap().issues.contains(issue)
        }) {
            self.focused_issue = None;
            self.locate_pending = false;
        }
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
                    });
                });
                if ui.add_enabled(!self.undo.is_empty(),egui::Button::new("Undo")).clicked(){
                    let undo = self.undo.pop().unwrap();
                    *pcb = undo.board;
                    if let Some(previous) = undo.prior_sync { *synced = previous; }
                    self.invalidate();
                    self.status="Board edit undone.".into();
                }
                ui.separator();
                if ui.add_enabled(!stale && issue_count==0 && !pcb.footprints.is_empty(),egui::Button::new("Export for JLCPCB"))
                    .on_disabled_hover_text("Send the latest schematic to the board and clear the design-rule issues first.")
                    .clicked(){
                    self.export(pcb);
                }
            });
        });
        egui::SidePanel::right("board-settings")
            .default_width(235.)
            .show(ctx, |ui| {
                ui.heading("Board");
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
                if let Some(part) = self.selected.and_then(|i| pcb.footprints.get(i)) {
                    ui.separator();
                    ui.label(format!("{} · {}", part.reference, part.value));
                    if !part.purpose.is_empty() {
                        ui.label(egui::RichText::new(format!("Used for: {}", part.purpose)).color(crate::schematic::PURPOSE));
                    }
                    let code = self.lcsc.entry(part.reference.clone()).or_default();
                    ui.horizontal(|ui| {
                        ui.label("LCSC");
                        ui.add(egui::TextEdit::singleline(code).hint_text("C123456"));
                    });
                    if ui.button("Rotate 90°").clicked() {
                        self.checkpoint(pcb.clone());
                        let part = &mut pcb.footprints[self.selected.unwrap()];
                        part.rotation_deg = (part.rotation_deg + 90.).rem_euclid(360.);
                        self.checks = None;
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
                if let Some(checks) = &self.checks {
                    ui.strong(format!("Design rules · {}", checks.issues.len()));
                    ui.weak(format!("{} connections left", checks.links.len()));
                    ui.weak("Click a check to locate it.");
                    let busy = self.anchor.is_some() || self.moving.is_some();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for issue in &checks.issues {
                            let [x, y] = issue.at;
                            let side = match issue.side {
                                Some(Side::Top) => "Top",
                                Some(Side::Bottom) => "Bottom",
                                None => "Either layer",
                            };
                            let text = egui::RichText::new(&issue.detail).color(AMBER);
                            let enabled = !busy && x.is_finite() && y.is_finite();
                            if ui.add_enabled(
                                enabled,
                                egui::SelectableLabel::new(self.focused_issue.as_ref() == Some(issue), text),
                            )
                            .on_hover_text(format!("{side} · X {x:.2} · Y {y:.2} mm · Click to locate"))
                            .on_disabled_hover_text(if busy {
                                "Finish or cancel the current route or move first."
                            } else {
                                "This check has no finite location to show."
                            })
                            .clicked() {
                                self.focused_issue = Some(issue.clone());
                                self.locate_pending = true;
                                if let Some(side) = issue.side {
                                    self.side = side;
                                }
                            }
                        }
                    });
                }
            });
        egui::TopBottomPanel::bottom("board-status").show(ctx,|ui|{
            ui.label(if self.status.is_empty() {
                match self.tool {
                    Tool::Route=>"Drag from a pad to route. V places a via at the cursor and switches layers. Esc cancels.",
                    Tool::Move=>"Drag a footprint. Use Undo if moving it disconnects existing copper.",
                    Tool::InspectNet=>"Click a pad, track or via on this layer to inspect its net. No edits. Esc clears.",
                }
            }else{&self.status});
        });
        egui::CentralPanel::default().show(ctx, |ui| self.canvas(ui, pcb));
        if self.checks.is_none() {
            ctx.request_repaint();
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
        let files = match fab::files(pcb, &self.lcsc) {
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

    fn canvas(&mut self, ui: &mut egui::Ui, board: &mut Pcb) {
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
        if std::mem::take(&mut self.locate_pending) {
            if let Some(issue) = &self.focused_issue {
                canvas.centre_on(response.rect, issue.at, &mut self.pan);
            }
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
            self.focused_issue = None;
            self.highlighted_net = None;
        }
        if self.tool == Tool::Route {
            let dragging = response.drag_started_by(egui::PointerButton::Primary);
            if dragging && self.anchor.is_none() {
                self.anchor = press.and_then(|p| copper_anchor(board, self.side, p, tolerance));
                self.selected = press.and_then(|p| part_at(board, p));
            }
            let cursor = mouse.map(|p| canvas.world(p));
            if let Some(p) = cursor.filter(|_| {
                !ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::V))
            }) {
                if let Some(anchor) = self.anchor {
                    self.commit_route(board, anchor, snap(p), true);
                }
            }
            if let Some(p) = cursor.filter(|_| response.clicked() || release) {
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
            if let Some((moving, mouse)) = self.moving.as_mut().zip(mouse) {
                let current = canvas.world(mouse);
                let delta = [current[0] - moving.origin[0], current[1] - moving.origin[1]];
                moving.position = snap([
                    board.footprints[moving.index].at[0] + delta[0],
                    board.footprints[moving.index].at[1] + delta[1],
                ]);
            }
            if release {
                if let Some(moving) = self.moving.take().filter(|_| mouse.is_some()) {
                    self.checkpoint(board.clone());
                    board.footprints[moving.index].at = moving.position;
                    self.checks = None;
                }
            } else if response.clicked() {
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
            for issue in checks
                .issues
                .iter()
                .filter(|i| i.side.is_none_or(|side| side == self.side))
            {
                let selected = self.focused_issue.as_ref() == Some(issue);
                painter.circle_stroke(
                    canvas.screen(issue.at),
                    if selected { 10. } else { 5. },
                    Stroke::new(if selected { 2.5 } else { 1.2 }, AMBER),
                );
            }
        }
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

    #[test]
    fn saved_version_restore_isolates_old_board_undo_even_for_identical_copper() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let kernel = cad_occt::OcctKernel::default();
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
        assert_eq!(pcb, workspace.pcb);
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
        assert_eq!(workspace.pcb, pcb);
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
        workspace.pcb = pcb.clone();

        assert!(crate::restore_version_and_reset_previews(&mut doc, None, &version(path),
            &mut exploded, &mut animator, &mut motion, &mut fits, &mut workspace).is_ok());
        assert_eq!(crate::board::scene_board(&doc).unwrap(), pcb);
        assert_eq!(workspace.pcb, pcb);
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
        let kernel = cad_occt::OcctKernel::default();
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
                    editor.show(ctx, &mut board, false, &mut synced);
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
    fn drc_issue_click_centres_the_marker_and_keeps_board_unchanged() {
        let ctx = egui::Context::default();
        let mut board = Pcb::rectangle(60., 40.);
        let net = board.net("signal");
        board.tracks.push(cad_pcb::Track {
            side: Side::Bottom, start: [10., 12.], end: [20., 12.], width: 0.1, net,
        });
        board.vias.push(cad_pcb::Via { at: [45., 30.], diameter: 0.4, drill: 0.3, net });
        board.footprints.push(cad_pcb::library::part("R_0805", "R1", [25., 25.], 0.).unwrap());
        let before = board.clone();
        let mut editor = Editor { camera_zoom: 2., pan: Vec2::new(180., -110.), ..Editor::default() };
        let mut synced = None;
        let issues = route::drc(&board);
        let bottom = issues.iter().find(|i| i.rule == route::Rule::Width && i.side == Some(Side::Bottom)).unwrap().clone();
        let via = issues.iter().find(|i| i.rule == route::Rule::Width && i.side.is_none()).unwrap().clone();

        fn shape_find<T>(shape: &egui::Shape, predicate: &impl Fn(&egui::Shape) -> Option<T>) -> Option<T> {
            predicate(shape).or_else(|| match shape {
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| shape_find(s, predicate)),
                _ => None,
            })
        }
        fn find<T>(output: &egui::FullOutput, predicate: impl Fn(&egui::Shape) -> Option<T>) -> Option<T> {
            output.shapes.iter().find_map(|s| shape_find(&s.shape, &predicate))
        }
        fn button(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
            find(output, |shape| match shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.pos + text.galley.size() / 2.)
                }
                _ => None,
            }).unwrap_or_else(|| panic!("Missing button {label}"))
        }
        fn marker(output: &egui::FullOutput) -> Option<egui::Pos2> {
            find(output, |shape| match shape {
                egui::Shape::Circle(c) if c.radius == 10. && c.stroke.color == AMBER => Some(c.center),
                _ => None,
            })
        }
        fn centre(output: &egui::FullOutput) -> egui::Pos2 {
            find(output, |shape| match shape {
                egui::Shape::Rect(r) if r.fill == schematic::BG => Some(r.rect.center()),
                _ => None,
            }).unwrap()
        }
        let frame = |editor: &mut Editor, board: &mut Pcb, synced: &mut Option<Schematic>, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1400., 900.))),
                    events, ..Default::default()
                },
                |ctx| editor.show(ctx, board, false, synced),
            )
        };
        let click = |editor: &mut Editor, board: &mut Pcb, synced: &mut Option<Schematic>, label: &str| {
            let output = frame(editor, board, synced, vec![]);
            let pos = button(&output, label);
            let press = |pressed| egui::Event::PointerButton {
                pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
            };
            frame(editor, board, synced, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(editor, board, synced, vec![press(false)])
        };
        frame(&mut editor, &mut board, &mut synced, vec![]);
        let original = frame(&mut editor, &mut board, &mut synced, vec![]);
        assert!(marker(&original).is_none());
        assert_eq!(editor.side, Side::Top);

        // While a route is in progress, clicking an issue is a no-op.
        editor.anchor = Some(Anchor { at: [10., 12.], net });
        let busy = click(&mut editor, &mut board, &mut synced, &bottom.detail);
        assert!(marker(&busy).is_none());
        assert!(editor.anchor.is_some());
        assert_eq!(editor.side, Side::Top);
        editor.anchor = None;

        // A part drag must not be silently cancelled by locating a check.
        editor.tool = Tool::Move;
        editor.moving = Some(Moving { index: 0, origin: [25., 25.], position: [26., 25.] });
        let busy = click(&mut editor, &mut board, &mut synced, &bottom.detail);
        assert!(marker(&busy).is_none());
        assert!(editor.moving.is_some());
        assert_eq!(editor.side, Side::Top);
        assert_eq!(board, before);
        editor.moving = None;
        editor.tool = Tool::Route;

        // The actual Bottom-layer DRC width check changes side and pans its
        // midpoint to the center, without changing the user's zoom.
        let located = click(&mut editor, &mut board, &mut synced, &bottom.detail);
        assert_eq!(editor.side, Side::Bottom);
        assert_eq!(editor.focused_issue.as_ref(), Some(&bottom));
        assert_eq!(editor.camera_zoom, 2.);
        assert!(marker(&located).unwrap().distance(centre(&located)) < 0.01);
        assert_eq!(board, before);
        assert!(editor.undo.is_empty());

        // A side-agnostic via check leaves the current side alone and
        // centers its own marker, not the previous track marker.
        let previous_pan = editor.pan;
        let located = click(&mut editor, &mut board, &mut synced, &via.detail);
        assert_eq!(editor.side, Side::Bottom);
        assert_eq!(editor.focused_issue.as_ref(), Some(&via));
        assert_eq!(editor.camera_zoom, 2.);
        assert_ne!(editor.pan, previous_pan);
        assert!(marker(&located).unwrap().distance(centre(&located)) < 0.01);
        assert_eq!(board, before);
        assert!(editor.undo.is_empty());

        // Once the DRC is recomputed and the selected issue disappears, its
        // highlight must not linger or move the camera again.
        board.vias[0].diameter = board.rules.via_diameter;
        editor.checks = None;
        let pan = editor.pan;
        let refreshed = frame(&mut editor, &mut board, &mut synced, vec![]);
        assert!(editor.focused_issue.is_none() && marker(&refreshed).is_none());
        assert_eq!(editor.pan, pan);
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
                |ctx| editor.show(ctx, board, false, synced),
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
            }).is_some()), "airwire keeps its dashed shape and correct color");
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
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.pos + text.galley.size() / 2.)
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        let button = output
            .shapes
            .iter()
            .find_map(|s| find(&s.shape, "Show in 3D"))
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
