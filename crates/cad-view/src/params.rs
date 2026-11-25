//! Parameters: named sizes like `wall = 2` or `clearance = 0.3`.
//!
//! - Any number box takes a name or a sum instead of a number: `wall`,
//!   `wall*2`, `(40 - wall) / 2`.
//! - A step in a body's History can be linked to a parameter. Change the
//!   parameter and every linked step changes with it, in one undo step.
//!
//! Kept in the document as lines (`value wall 2`, `link wall #3 step 1`), so
//! they save with the scene and undo like everything else.
use crate::history::{describe, resized};
use cad_model::{Body, BodyId, Document};
use cad_occt::OcctKernel;
use egui::{Color32, RichText};
use std::cell::RefCell;

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub name: String,
    /// Body number (see `BodyId::number`) and which step of its History.
    pub body: usize,
    pub step: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Params {
    pub values: Vec<(String, f64)>,
    pub links: Vec<Link>,
    /// Lines that aren't parameters (sketch constraints), kept as they are.
    other: Vec<String>,
}

pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Params {
    pub fn read(doc: &Document) -> Self {
        let mut p = Self::default();
        for line in doc.params() {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                ["value", name, v] if valid_name(name) => {
                    if let Ok(v) = v.parse::<f64>() {
                        p.values.push(((*name).to_owned(), v));
                    }
                }
                ["link", name, body, "step", step] => {
                    if let (Some(Ok(body)), Ok(step)) =
                        (body.strip_prefix('#').map(str::parse::<usize>), step.parse::<usize>())
                    {
                        p.links.push(Link { name: (*name).to_owned(), body, step });
                    }
                }
                _ => p.other.push(line.clone()),
            }
        }
        p
    }

    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self.values.iter().map(|(n, v)| format!("value {n} {v}")).collect();
        out.extend(self.links.iter().map(|l| format!("link {} #{} step {}", l.name, l.body, l.step)));
        out.extend(self.other.iter().cloned());
        out
    }

    pub fn value(&self, name: &str) -> Option<f64> {
        self.values.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }

    pub fn link_for(&self, body: BodyId, step: usize) -> Option<&Link> {
        self.links.iter().find(|l| l.body == body.number() && l.step == step)
    }

    /// The bodies whose linked steps don't match their parameters, rebuilt.
    fn rebuilt(&self, doc: &Document, kernel: &OcctKernel) -> Result<Vec<(BodyId, Body)>, String> {
        let mut out = Vec::new();
        for id in doc.ids() {
            let links: Vec<&Link> = self.links.iter().filter(|l| l.body == id.number()).collect();
            if links.is_empty() {
                continue;
            }
            let body = &doc.bodies()[doc.index_of(id).expect("live id")];
            let mut steps = body.features().to_vec();
            let mut changed = false;
            for link in links {
                let (Some(v), Some(step)) = (self.value(&link.name), steps.get(link.step)) else {
                    continue;
                };
                if describe(step).1.is_some_and(|(_, now, _)| (now - v).abs() > 1e-12) {
                    steps[link.step] = resized(step, v);
                    changed = true;
                }
            }
            if changed {
                let name = doc.body_info(id).name;
                let new = body.with_steps(steps).map_err(|e| format!("{name}: {e}"))?;
                kernel
                    .evaluate(&new)
                    .as_ref()
                    .as_ref()
                    .map_err(|e| format!("{name} won't rebuild: {e}"))?;
                out.push((id, new));
            }
        }
        Ok(out)
    }

    /// Save these parameters, rebuilding every body they drive, as one undo step.
    pub fn commit(&self, doc: &mut Document, kernel: &OcctKernel, step_name: &str) -> Result<(), String> {
        let bodies = self.rebuilt(doc, kernel)?;
        let before = doc.history_depth();
        doc.change_params(self.lines(), bodies)?;
        if doc.history_depth() > before {
            doc.name_last_step(step_name);
        }
        Ok(())
    }
}

// ---- Sums in number boxes ------------------------------------------------

thread_local! {
    static VALUES: RefCell<Vec<(String, f64)>> = const { RefCell::new(Vec::new()) };
}

/// Make this document's parameters available to every number box.
pub fn publish(doc: &Document) {
    let values = Params::read(doc).values;
    VALUES.with(|v| *v.borrow_mut() = values);
}

/// What a number box makes of typed text: a number, a parameter, or a sum.
pub fn parse(text: &str) -> Option<f64> {
    let text = text.trim().trim_end_matches("mm").trim_end_matches('°').trim();
    VALUES.with(|v| eval(text, &v.borrow()))
}

/// Work out a sum like `(40 - wall) / 2` with + − × ÷, brackets and names.
pub fn eval(text: &str, values: &[(String, f64)]) -> Option<f64> {
    let tokens: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut at = 0;
    let v = sum(&tokens, &mut at, values)?;
    (at == tokens.len() && v.is_finite()).then_some(v)
}

fn sum(t: &[char], at: &mut usize, values: &[(String, f64)]) -> Option<f64> {
    let mut v = product(t, at, values)?;
    while let Some(&op) = t.get(*at) {
        if op != '+' && op != '-' {
            break;
        }
        *at += 1;
        let r = product(t, at, values)?;
        v = if op == '+' { v + r } else { v - r };
    }
    Some(v)
}

fn product(t: &[char], at: &mut usize, values: &[(String, f64)]) -> Option<f64> {
    let mut v = unary(t, at, values)?;
    while let Some(&op) = t.get(*at) {
        if !matches!(op, '*' | '/' | '×' | '÷') {
            break;
        }
        *at += 1;
        let r = unary(t, at, values)?;
        v = if matches!(op, '*' | '×') { v * r } else { v / r };
    }
    Some(v)
}

fn unary(t: &[char], at: &mut usize, values: &[(String, f64)]) -> Option<f64> {
    match t.get(*at)? {
        '-' | '−' => {
            *at += 1;
            Some(-unary(t, at, values)?)
        }
        '+' => {
            *at += 1;
            unary(t, at, values)
        }
        '(' => {
            *at += 1;
            let v = sum(t, at, values)?;
            (t.get(*at) == Some(&')')).then(|| *at += 1)?;
            Some(v)
        }
        c if c.is_ascii_digit() || *c == '.' => {
            let start = *at;
            while t.get(*at).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
                *at += 1;
            }
            t[start..*at].iter().collect::<String>().parse().ok()
        }
        c if c.is_ascii_alphabetic() || *c == '_' => {
            let start = *at;
            while t.get(*at).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_') {
                *at += 1;
            }
            let name: String = t[start..*at].iter().collect();
            values.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
        }
        _ => None,
    }
}

// ---- The Parameters tab --------------------------------------------------

#[derive(Default)]
pub struct Panel {
    new_name: String,
    new_value: f64,
    /// A value being typed, applied on Enter or leaving the box.
    editing: Option<(String, f64)>,
    error: Option<String>,
}

impl Panel {
    pub fn ui(&mut self, ui: &mut egui::Ui, doc: &mut Document, kernel: &OcctKernel) {
        let mut params = Params::read(doc);
        ui.label(
            RichText::new("Named sizes. Type a name or a sum (wall*2) in any number box, or link a History step to one so it follows.")
                .weak(),
        );
        let mut change: Option<(Params, String)> = None;
        egui::Grid::new("params").num_columns(3).spacing([6., 4.]).show(ui, |ui| {
            for (name, value) in params.values.clone() {
                ui.label(RichText::new(&name).monospace());
                let mut shown = match &self.editing {
                    Some((n, v)) if *n == name => *v,
                    _ => value,
                };
                let response = ui.add(
                    egui::DragValue::new(&mut shown)
                        .speed(0.05)
                        .custom_formatter(|v, _| {
                            let t = format!("{v:.6}");
                            t.trim_end_matches('0').trim_end_matches('.').to_string()
                        })
                        .custom_parser(parse),
                );
                if response.changed() {
                    self.editing = Some((name.clone(), shown));
                }
                let finished = response.lost_focus() || response.drag_stopped();
                if finished {
                    if let Some((n, v)) = self.editing.take().filter(|(n, _)| *n == name) {
                        let mut p = params.clone();
                        if let Some(slot) = p.values.iter_mut().find(|(k, _)| *k == n) {
                            slot.1 = v;
                        }
                        change = Some((p, format!("{n} = {}", trimmed(v))));
                    }
                }
                let uses = params.links.iter().filter(|l| l.name == name).count();
                ui.horizontal(|ui| {
                    if uses > 0 {
                        ui.weak(format!("{uses}×"))
                            .on_hover_text(format!("Drives {uses} step{}", if uses == 1 { "" } else { "s" }));
                    }
                    if ui.small_button("×").on_hover_text("Remove (its links too)").clicked() {
                        let mut p = params.clone();
                        p.values.retain(|(k, _)| *k != name);
                        p.links.retain(|l| l.name != name);
                        change = Some((p, format!("Remove {name}")));
                    }
                });
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_name).hint_text("name").desired_width(70.));
            ui.add(egui::DragValue::new(&mut self.new_value).speed(0.05).custom_parser(parse));
            if ui.button("Add").clicked() {
                let name = self.new_name.trim().to_owned();
                if !valid_name(&name) {
                    self.error = Some("Names start with a letter: wall, lid_gap, m3_hole".into());
                } else if params.value(&name).is_some() {
                    self.error = Some(format!("There's already a {name}"));
                } else {
                    let mut p = params.clone();
                    p.values.push((name.clone(), self.new_value));
                    change = Some((p, format!("Add {name}")));
                    self.new_name.clear();
                }
            }
        });
        if let Some((p, step)) = change {
            match p.commit(doc, kernel, &step) {
                Ok(()) => {
                    self.error = None;
                    params = p;
                }
                Err(e) => self.error = Some(e),
            }
        }
        let _ = params;
        if let Some(e) = &self.error {
            ui.colored_label(Color32::LIGHT_RED, e);
        }
    }
}

fn trimmed(v: f64) -> String {
    let t = format!("{v:.6}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The History panel's link menu for one step: link it to a parameter (its
/// size changes to the parameter's) or unlink it.
pub fn link_menu(ui: &mut egui::Ui, doc: &mut Document, kernel: &OcctKernel, id: BodyId, step: usize) -> Option<String> {
    let params = Params::read(doc);
    let linked = params.link_for(id, step).map(|l| l.name.clone());
    if params.values.is_empty() && linked.is_none() {
        return None;
    }
    let mut result = None;
    let label = linked.as_ref().map_or("🔗".to_owned(), |n| format!("= {n}"));
    ui.menu_button(label, |ui| {
        for (name, value) in &params.values {
            if ui.button(format!("{name}  ({})", trimmed(*value))).clicked() {
                let mut p = params.clone();
                p.links.retain(|l| !(l.body == id.number() && l.step == step));
                p.links.push(Link { name: name.clone(), body: id.number(), step });
                result = Some(p.commit(doc, kernel, &format!("Link step to {name}")).err().unwrap_or_default());
                ui.close_menu();
            }
        }
        if linked.is_some() && ui.button("Unlink").clicked() {
            let mut p = params.clone();
            p.links.retain(|l| !(l.body == id.number() && l.step == step));
            result = Some(p.commit(doc, kernel, "Unlink step").err().unwrap_or_default());
            ui.close_menu();
        }
    })
    .response
    .on_hover_text("Link this size to a parameter");
    result.filter(|e| !e.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Feature;

    #[test]
    fn sums_work_with_names() {
        let v = vec![("wall".to_owned(), 2.), ("w".to_owned(), 40.)];
        assert_eq!(eval("wall*2", &v), Some(4.));
        assert_eq!(eval("(w - wall) / 2", &v), Some(19.));
        assert_eq!(eval("-wall + 3.5", &v), Some(1.5));
        assert_eq!(eval("12", &v), Some(12.));
        assert_eq!(eval("nope", &v), None);
        assert_eq!(eval("2 +", &v), None);
        assert_eq!(eval("1/0", &v), None);
    }

    #[test]
    fn changing_a_parameter_rebuilds_every_linked_step_in_one_undo() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        for x in [0., 30.] {
            let block = Body::extrude_rectangle([x, 0., 0.], 20., 20., 8.).unwrap();
            let centre = [x + 10., 10., 8.];
            let hole = Feature::Hole { centre, direction: [0., 0., -1.], diameter: 3. };
            doc.add(block.drawn().with_feature(hole).unwrap());
        }
        let ids: Vec<BodyId> = doc.ids().collect();
        let mut p = Params::default();
        p.values.push(("hole".into(), 3.));
        for id in &ids {
            p.links.push(Link { name: "hole".into(), body: id.number(), step: 0 });
        }
        p.commit(&mut doc, &kernel, "Add hole").unwrap();
        let depth = doc.history_depth();
        // hole = 5: both bodies' holes grow, as one step.
        let mut q = Params::read(&doc);
        q.values[0].1 = 5.;
        q.commit(&mut doc, &kernel, "hole = 5").unwrap();
        assert_eq!(doc.history_depth(), depth + 1);
        for b in doc.bodies() {
            assert!(matches!(b.features()[0], Feature::Hole { diameter, .. } if diameter == 5.));
        }
        doc.undo();
        assert!(matches!(doc.bodies()[1].features()[0], Feature::Hole { diameter, .. } if diameter == 3.));
        assert_eq!(Params::read(&doc).value("hole"), Some(3.));
    }

    #[test]
    fn other_lines_survive() {
        let mut doc = Document::default();
        doc.set_params(vec!["value a 1".into(), "constraint horizontal 3".into()]);
        let p = Params::read(&doc);
        assert_eq!(p.lines(), vec!["value a 1".to_owned(), "constraint horizontal 3".to_owned()]);
    }
}
