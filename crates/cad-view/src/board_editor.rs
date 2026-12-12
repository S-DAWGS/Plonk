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

    /// Reroute every connection so tracks don't overlap, as one undo step.
    pub(crate) fn tidy_wiring(&mut self, pcb: &mut Pcb) {
        let before = pcb.clone();
        match route::tidy_wiring(pcb) {
            Ok(_) if *pcb == before => self.status = "The wiring is already tidy.".into(),
            Ok(done) => {
                self.checkpoint(before);
                self.invalidate();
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
        egui::TopBottomPanel::top("board-tools").show(ctx,|ui|{
            ui.horizontal_wrapped(|ui|{
                let routing=ui.selectable_value(&mut self.tool,Tool::Route,"Route").changed();
                let moving=ui.selectable_value(&mut self.tool,Tool::Move,"Move part").changed();
                if routing || moving {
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
                        if ui.button("Tidy wiring").on_hover_text("Clear every track and via, then route each connection again so no tracks overlap. Parts stay where they are.").clicked() {
                            self.tidy_wiring(pcb);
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
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for issue in &checks.issues {
                            let [x, y] = issue.at;
                            ui.colored_label(AMBER, &issue.detail)
                                .on_hover_text(format!("X {x:.2} · Y {y:.2} mm"));
                        }
                    });
                }
            });
        egui::TopBottomPanel::bottom("board-status").show(ctx,|ui|{
            ui.label(if self.status.is_empty() {
                match self.tool {
                    Tool::Route=>"Drag from a pad to route, or drag a part to move it. V places a via at the cursor and switches layers. Esc cancels.",
                    Tool::Move=>"Drag a footprint. Use Undo if moving it disconnects existing copper.",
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
        let canvas = Canvas::new(
            ui,
            &response,
            board.bounds().unwrap_or(([0., 0.], [70., 55.])),
            &mut self.camera_zoom,
            &mut self.pan,
        );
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
        } else {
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
                        Stroke::new(1., Color32::from_rgb(188, 173, 100)),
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
            painter.line_segment(
                [canvas.screen(t.start), canvas.screen(t.end)],
                Stroke::new((t.width as f32 * canvas.scale).max(1.), color),
            );
        }
        for v in &board.vias {
            let p = canvas.screen(v.at);
            painter.circle_filled(p, (v.diameter as f32 * canvas.scale / 2.).max(2.), MINT);
            painter.circle_filled(p, v.drill as f32 * canvas.scale / 2., schematic::BG);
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
                    painter.add(egui::Shape::convex_polygon(
                        route::pad_outline(part, p, 0.)
                            .into_iter()
                            .map(|p| canvas.screen(p))
                            .collect(),
                        fill,
                        Stroke::NONE,
                    ));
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
                painter.circle_stroke(canvas.screen(issue.at), 5., Stroke::new(1.2, AMBER));
            }
        }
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
    if let Some(pad) = route::pick_pad(pcb, side, p, tolerance).filter(|hit| hit.net != NetId(0)) {
        return Some(Anchor {
            at: pad.at,
            net: pad.net,
        });
    }
    let through = pcb
        .vias
        .iter()
        .filter(|v| v.net != NetId(0) && distance(v.at, p) <= v.diameter / 2. + tolerance)
        .map(|v| Anchor {
            at: v.at,
            net: v.net,
        });
    let traces = pcb
        .tracks
        .iter()
        .filter(|t| t.side == side && t.net != NetId(0))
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
                |ctx| editor.show(ctx, board, false, &mut synced),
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
    fn tidy_wiring_reroutes_overlapping_tracks_as_one_undo_step() {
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
        assert!(!route::drc(&board).is_empty(), "crossing tracks break the rules");
        let mut editor = Editor::default();
        let before = board.clone();
        editor.tidy_wiring(&mut board);
        assert!(route::drc(&board).is_empty(), "{:?}", route::drc(&board));
        assert!(route::ratsnest(&board).is_empty(), "everything is connected");
        assert!(editor.status.starts_with("Routed 2 connections"), "{}", editor.status);
        assert_eq!(editor.undo.len(), 1);
        assert_eq!(editor.undo[0].board, before, "undo brings the old tracks back");
        let routed = board.clone();
        editor.tidy_wiring(&mut board);
        assert_eq!(board, routed);
        assert_eq!(editor.status, "The wiring is already tidy.");
        assert_eq!(editor.undo.len(), 1);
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
