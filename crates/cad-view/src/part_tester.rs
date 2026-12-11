//! The parts picker (shelves plus search) and the Part tester window, which
//! wires one part to a supply and shows whether it survives.
use crate::schematic::{AMBER, INK, MINT};
use cad_pcb::library::{self, Info};
use cad_sch::sim::{self, Bench, Level, Setup};
use egui::Color32;

pub(crate) const RED: Color32 = Color32::from_rgb(255, 112, 112);

pub(crate) fn level_colour(level: Level) -> Color32 {
    match level {
        Level::Good => MINT,
        Level::Note => INK,
        Level::Warn => AMBER,
        Level::Bad => RED,
    }
}

/// "Max 25.0 mA · 5.00 V" for the picker's hover text.
pub(crate) fn ratings_text(info: &Info) -> String {
    let r = info.ratings;
    let mut bits = Vec::new();
    if let Some(a) = r.amps {
        bits.push(sim::amps_text(a));
    }
    if let Some(w) = r.watts {
        bits.push(sim::watts_text(w));
    }
    if let Some(v) = r.volts {
        bits.push(sim::volts_text(v));
    }
    if bits.is_empty() {
        info.id.to_owned()
    } else {
        format!("{} · max {}", info.id, bits.join(", "))
    }
}

/// Searchable shelves of parts. `extra` adds a "Power symbols" shelf.
/// Returns true when the choice changed.
pub(crate) fn picker(
    ui: &mut egui::Ui,
    id: &str,
    search: &mut String,
    extra: &[&'static str],
    chosen: &mut String,
) -> bool {
    let mut changed = false;
    ui.add(
        egui::TextEdit::singleline(search)
            .hint_text("Search parts")
            .desired_width(f32::INFINITY),
    );
    let searching = !search.trim().is_empty();
    egui::ScrollArea::vertical()
        .id_source((id, "shelves"))
        .max_height(360.)
        .show(ui, |ui| {
            for (category, parts) in library::find(search) {
                let holds = parts.iter().any(|p| p.id == chosen.as_str());
                egui::CollapsingHeader::new(category.title())
                    .id_source((id, category))
                    .open(searching.then_some(true))
                    .default_open(holds)
                    .show(ui, |ui| {
                        for part in parts {
                            if ui
                                .selectable_label(chosen.as_str() == part.id, part.title)
                                .on_hover_text(ratings_text(part))
                                .clicked()
                            {
                                *chosen = part.id.into();
                                changed = true;
                            }
                        }
                    });
            }
            let wanted = search.trim().to_lowercase();
            let extra: Vec<_> = extra
                .iter()
                .filter(|e| e.to_lowercase().contains(&wanted) || "power".contains(&wanted))
                .collect();
            if !extra.is_empty() {
                egui::CollapsingHeader::new("Power symbols")
                    .id_source((id, "power"))
                    .open(searching.then_some(true))
                    .default_open(extra.iter().any(|e| **e == chosen.as_str()))
                    .show(ui, |ui| {
                        for &&name in &extra {
                            if ui.selectable_label(chosen.as_str() == name, name).clicked() {
                                *chosen = name.into();
                                changed = true;
                            }
                        }
                    });
            }
        });
    changed
}

pub(crate) struct PartTester {
    pub(crate) open: bool,
    part: String,
    value: String,
    search: String,
    bench: Bench,
}

impl Default for PartTester {
    fn default() -> Self {
        Self {
            open: false,
            part: "LED_0805".into(),
            value: "LED red".into(),
            search: String::new(),
            bench: Bench::default(),
        }
    }
}

impl PartTester {
    pub(crate) fn show(&mut self, ctx: &egui::Context) {
        let mut open = self.open;
        egui::Window::new("Part tester")
            .open(&mut open)
            .default_width(440.)
            .resizable(true)
            .show(ctx, |ui| self.contents(ui));
        self.open = open;
    }

    fn contents(&mut self, ui: &mut egui::Ui) {
        ui.weak("Wire one part to a supply and see if it survives.");
        ui.columns(2, |cols| {
            if picker(&mut cols[0], "tester", &mut self.search, &[], &mut self.part) {
                self.value = library::part(&self.part, "X1", [0.; 2], 0.)
                    .map(|p| p.value)
                    .unwrap_or_default();
            }
            let ui = &mut cols[1];
            let info = library::info_for(&self.part);
            ui.strong(info.map_or(self.part.as_str(), |i| i.title));
            ui.horizontal(|ui| {
                ui.label("Value");
                ui.text_edit_singleline(&mut self.value);
            });
            let setup = sim::setup_for(&self.part);
            let b = &mut self.bench;
            let volts = |ui: &mut egui::Ui, label: &str, v: &mut f64| {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.add(
                        egui::DragValue::new(v)
                            .speed(0.05)
                            .clamp_range(0.1..=48.)
                            .suffix(" V"),
                    );
                });
            };
            match setup {
                Setup::Series => {
                    volts(ui, "Supply", &mut b.supply);
                    ui.horizontal(|ui| {
                        ui.label("Resistor");
                        ui.add(
                            egui::DragValue::new(&mut b.series_ohms)
                                .speed(5.)
                                .clamp_range(0. ..=1e6)
                                .suffix(" Ω"),
                        );
                    })
                    .response
                    .on_hover_text("In series with the part. 0 means wired straight to the supply.");
                    if self.part == "Button_6mm" {
                        ui.checkbox(&mut b.pressed, "Held down");
                    }
                }
                Setup::Across => volts(ui, "Voltage across", &mut b.supply),
                Setup::Regulator => {
                    volts(ui, "Input", &mut b.supply);
                    load(ui, &mut b.load_amps);
                }
                Setup::Switch => {
                    volts(ui, "Supply", &mut b.supply);
                    ui.horizontal(|ui| {
                        ui.label("Load");
                        ui.add(
                            egui::DragValue::new(&mut b.series_ohms)
                                .speed(5.)
                                .clamp_range(1. ..=1e6)
                                .suffix(" Ω"),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Gate");
                        ui.add(
                            egui::DragValue::new(&mut b.gate)
                                .speed(0.05)
                                .clamp_range(0. ..=20.)
                                .suffix(" V"),
                        );
                    });
                }
                Setup::Supply => {
                    if self.part != "USB_C_Power" {
                        volts(ui, "Voltage", &mut b.supply);
                    }
                    load(ui, &mut b.load_amps);
                }
                Setup::None => {}
            }
            ui.separator();
            match sim::bench(&self.part, &self.value, self.bench) {
                Ok(out) => {
                    let colour = level_colour(out.result.level);
                    ui.colored_label(
                        colour,
                        egui::RichText::new(match out.result.level {
                            Level::Good | Level::Note => "✓ Fine",
                            Level::Warn => "⚠ Close to its limits",
                            Level::Bad => "✕ It won't survive this",
                        })
                        .strong(),
                    );
                    ui.label(&out.result.summary);
                    if out.result.watts > 0.0005 {
                        ui.weak(format!("Heat: {}", sim::watts_text(out.result.watts)));
                    }
                    for f in &out.findings {
                        ui.colored_label(level_colour(f.level), &f.text);
                    }
                    for tip in &out.tips {
                        ui.label(format!("→ {tip}"));
                    }
                }
                Err(error) => {
                    ui.weak(error);
                }
            }
        });
    }
}

fn load(ui: &mut egui::Ui, amps: &mut f64) {
    let mut ma = *amps * 1000.;
    ui.horizontal(|ui| {
        ui.label("Load");
        if ui
            .add(
                egui::DragValue::new(&mut ma)
                    .speed(5.)
                    .clamp_range(0. ..=5000.)
                    .suffix(" mA"),
            )
            .changed()
        {
            *amps = ma / 1000.;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tester_draws_every_part() {
        let ctx = egui::Context::default();
        let mut tester = PartTester {
            open: true,
            ..PartTester::default()
        };
        for info in library::PARTS {
            tester.part = info.id.into();
            tester.value = library::part(info.id, "X1", [0.; 2], 0.).unwrap().value;
            let _ = ctx.run(egui::RawInput::default(), |ctx| tester.show(ctx));
        }
        assert!(tester.open);
    }
}
