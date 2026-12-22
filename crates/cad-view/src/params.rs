//! Parameters: named sizes like `wall = 2` or `clearance = 0.3`.
//!
//! - Any number box takes a name or a sum instead of a number: `wall`,
//!   `wall*2`, `(40 - wall) / 2`.
//! - A step in a body's History can be linked to a parameter. Change the
//!   parameter and every linked step changes with it, in one undo step.
//!
//! Kept in the document as lines (`value wall 2`, `link wall #3 step 1`), so
//! they save with the scene and undo like everything else.
//!
//! A template adds friendly sliders for some parameters, and a title:
//!
//! ```text
//! template | Mounting plate | A flat plate with four screw holes.
//! ui width 4 20 0.5 cm 8 | Width | How wide the plate is
//! ```
//!
//! A `ui` line is `NAME MIN MAX STEP UNIT DEFAULT | Label | Help`. Its numbers are
//! in the unit shown on screen (`mm`, `cm`, `in`, `°` or `x` for a plain count);
//! the `value` line stays in mm. Text after a `|` escapes `\`, `|`, `#` and line
//! breaks as `\\`, `\|`, `\#` and `\n`, so no build mistakes it for a body
//! number or a new field. Builds before templates keep these lines untouched.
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

/// The unit a slider shows. Values are stored in mm (or degrees, or a count).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Mm,
    Cm,
    In,
    Degrees,
    Count,
}

impl Unit {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "mm" => Self::Mm,
            "cm" => Self::Cm,
            "in" => Self::In,
            "°" => Self::Degrees,
            "x" => Self::Count,
            _ => return None,
        })
    }

    /// How it's written in the file.
    pub fn word(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::In => "in",
            Self::Degrees => "°",
            Self::Count => "x",
        }
    }

    /// How it's shown next to a number: nothing for a plain count.
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Count => "",
            unit => unit.word(),
        }
    }

    /// Stored units in one shown unit.
    fn factor(self) -> f64 {
        match self {
            Self::Cm => 10.,
            Self::In => 25.4,
            Self::Mm | Self::Degrees | Self::Count => 1.,
        }
    }
}

/// A slider for one parameter. `min`, `max`, `step` and `default` are in `unit`.
#[derive(Clone, Debug, PartialEq)]
pub struct UiParam {
    pub name: String,
    pub min: f64,
    pub max: f64,
    /// Snap to `min + k × step`; 0 doesn't snap.
    pub step: f64,
    pub unit: Unit,
    pub default: f64,
    pub label: String,
    pub help: String,
}

impl UiParam {
    /// `shown` kept between `min` and `max`, snapped to the nearest step.
    pub fn clamp(&self, shown: f64) -> f64 {
        let mut v = if shown.is_finite() { shown } else { self.default };
        if self.step > 0. {
            v = self.min + ((v - self.min) / self.step).round() * self.step;
        }
        // Drop floating-point dust (0.30000000000000004) so values save neatly.
        v = (v * 1e9).round() / 1e9 + 0.;
        v.clamp(self.min, self.max)
    }

    /// A stored value (mm) in the shown unit.
    pub fn shown(&self, value: f64) -> f64 {
        ((value / self.unit.factor()) * 1e9).round() / 1e9 + 0.
    }

    /// A shown value in stored units (mm).
    pub fn stored(&self, shown: f64) -> f64 {
        ((shown * self.unit.factor()) * 1e9).round() / 1e9 + 0.
    }

    fn line(&self) -> String {
        let line = format!(
            "ui {} {} {} {} {} {} | {}",
            self.name,
            self.min,
            self.max,
            self.step,
            self.unit.word(),
            self.default,
            escape(&self.label)
        );
        with_text(line, &self.help)
    }

    fn read(words: &[&str], text: &[String]) -> Option<Self> {
        let [name, min, max, step, unit, default] = words else {
            return None;
        };
        let number = |w: &str| w.parse::<f64>().ok().filter(|v| v.is_finite());
        let p = UiParam {
            name: (*name).to_owned(),
            min: number(min)?,
            max: number(max)?,
            step: number(step)?,
            unit: Unit::parse(unit)?,
            default: number(default)?,
            label: text.first()?.clone(),
            help: text.get(1).cloned().unwrap_or_default(),
        };
        let fits = valid_name(name)
            && p.min < p.max
            && p.step >= 0.
            && (p.min..=p.max).contains(&p.default)
            && text.len() <= 2;
        fits.then_some(p)
    }
}

/// What a template says about itself, for the gallery.
#[derive(Clone, Debug, PartialEq)]
pub struct TemplateInfo {
    pub title: String,
    pub description: String,
}

impl TemplateInfo {
    fn line(&self) -> String {
        with_text(format!("template | {}", escape(&self.title)), &self.description)
    }
}

/// `line` with ` | text` added, unless `text` is empty.
fn with_text(line: String, text: &str) -> String {
    if text.is_empty() { line } else { format!("{line} | {}", escape(text)) }
}

/// Text for after a `|`: `\`, `|`, `#` and line breaks escaped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            '#' => out.push_str("\\#"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

/// A line's words and its `|` fields, unescaped and trimmed. `None` when the
/// text is badly escaped.
fn split(line: &str) -> Option<(Vec<&str>, Vec<String>)> {
    let Some((words, text)) = line.split_once('|') else {
        return Some((line.split_whitespace().collect(), Vec::new()));
    };
    let mut fields = vec![String::new()];
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => fields.last_mut()?.push(match chars.next()? {
                'n' => '\n',
                c @ ('\\' | '|' | '#') => c,
                _ => return None,
            }),
            '|' => fields.push(String::new()),
            c => fields.last_mut()?.push(c),
        }
    }
    let fields = fields.into_iter().map(|f| f.trim().to_owned()).collect();
    Some((words.split_whitespace().collect(), fields))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Params {
    /// Set when the scene is a template (`template | Title | Description`).
    pub template: Option<TemplateInfo>,
    pub values: Vec<(String, f64)>,
    pub links: Vec<Link>,
    /// Sliders, in the order they're shown.
    pub ui: Vec<UiParam>,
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
            if let Some((words, text)) = split(line).filter(|(_, text)| !text.is_empty()) {
                match words.as_slice() {
                    ["template"] if p.template.is_none() && text.len() <= 2 => {
                        p.template = Some(TemplateInfo {
                            title: text[0].clone(),
                            description: text.get(1).cloned().unwrap_or_default(),
                        });
                        continue;
                    }
                    ["ui", rest @ ..] => {
                        let ui = UiParam::read(rest, &text).filter(|u| p.ui_param(&u.name).is_none());
                        if let Some(ui) = ui {
                            p.ui.push(ui);
                            continue;
                        }
                    }
                    _ => {}
                }
                p.other.push(line.clone());
                continue;
            }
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
        // Older saved GRIDHAUS cells did not have stack ports. Supply the
        // default control in the in-memory parameter view only; opening or
        // reading the scene neither edits its geometry nor creates history.
        if crate::gridhaus::is_gridhaus(doc) {
            for control in [
                UiParam { name: "stack_ports".into(), min: 0., max: 1., step: 1., unit: Unit::Count, default: 0.,
                    label: "Stack magnet ports".into(), help: "Add matching blind top and bottom sockets".into() },
                UiParam { name: "magnet_diameter".into(), min: 5.8, max: 7., step: 0.1, unit: Unit::Mm, default: 6.3,
                    label: "Magnet pocket diameter".into(), help: "Shared side and stack pocket diameter; test your printed fit".into() },
                UiParam { name: "magnet_depth".into(), min: 3., max: 5., step: 0.1, unit: Unit::Mm, default: 4.2,
                    label: "Magnet pocket depth".into(), help: "Shared blind depth; retains at least 1 mm of nominal wall".into() },
            ] {
                if p.value(&control.name).is_none() { p.values.push((control.name.clone(), control.default)); }
                if p.ui_param(&control.name).is_none() { p.ui.push(control); }
            }
        }
        p
    }

    /// The lines to store: template, values, links, sliders, then the rest.
    /// Lines already in that order come back exactly as they were read.
    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self.template.iter().map(TemplateInfo::line).collect();
        out.extend(self.values.iter().map(|(n, v)| format!("value {n} {v}")));
        out.extend(self.links.iter().map(|l| format!("link {} #{} step {}", l.name, l.body, l.step)));
        out.extend(self.ui.iter().map(UiParam::line));
        out.extend(self.other.iter().cloned());
        out
    }

    pub fn ui_param(&self, name: &str) -> Option<&UiParam> {
        self.ui.iter().find(|u| u.name == name)
    }

    /// A slider's value in its shown unit: the parameter's, else its default.
    #[allow(dead_code)]
    pub fn ui_value(&self, name: &str) -> Option<f64> {
        let ui = self.ui_param(name)?;
        Some(self.value(name).map_or(ui.default, |v| ui.shown(v)))
    }

    /// Set a slider's parameter from a shown value, clamped and snapped first.
    /// Returns the shown value actually used, or `None` with no such slider.
    #[allow(dead_code)]
    pub fn set_ui(&mut self, name: &str, shown: f64) -> Option<f64> {
        let ui = self.ui_param(name)?;
        let shown = ui.clamp(shown);
        let stored = ui.stored(shown);
        match self.values.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = stored,
            None => self.values.push((name.to_owned(), stored)),
        }
        Some(shown)
    }

    /// Every slider back to its default.
    #[allow(dead_code)]
    pub fn reset(&mut self) {
        for ui in self.ui.clone() {
            self.set_ui(&ui.name, ui.default);
        }
    }

    pub fn value(&self, name: &str) -> Option<f64> {
        self.values.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }

    pub fn link_for(&self, body: BodyId, step: usize) -> Option<&Link> {
        self.links.iter().find(|l| l.body == body.number() && l.step == step)
    }

    /// The bodies whose linked steps don't match their parameters, rebuilt.
    pub(crate) fn rebuilt(&self, doc: &Document, kernel: &OcctKernel) -> Result<Vec<(BodyId, Body)>, String> {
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
        if crate::gridhaus::is_gridhaus(doc) {
            return crate::gridhaus::rebuild(self, doc, kernel, step_name);
        }
        let bodies = self.rebuilt(doc, kernel)?;
        let before = doc.history_depth();
        doc.change_params(self.lines(), bodies)?;
        if doc.history_depth() > before {
            doc.name_last_step(step_name);
        }
        Ok(())
    }
}

// ---- Live slider drags -----------------------------------------------------

/// A slider drag that rebuilds the part as it moves but leaves one undo step.
///
/// Each [`LiveEdit::update`] commits for real, so the view shows the new part;
/// [`LiveEdit::finish`] takes those steps back and commits the final values once.
/// A size the part can't be built at is refused and the last good one stays.
#[allow(dead_code)]
pub struct LiveEdit {
    /// Undo depth when the drag began.
    start: usize,
    /// The last values that rebuilt.
    good: Option<Params>,
}

/// What a slider says when the part won't rebuild at a size.
#[allow(dead_code)]
pub fn plain_error(detail: &str) -> String {
    format!("The part can't be made at that size, so it stays at the last size that worked. ({detail})")
}

// The Template panel calls these; drop this once it does.
#[allow(dead_code)]
impl LiveEdit {
    pub fn begin(doc: &Document) -> Self {
        Self { start: doc.history_depth(), good: None }
    }

    /// Rebuild with `params` for now. On failure nothing changes.
    pub fn update(&mut self, params: &Params, doc: &mut Document, kernel: &OcctKernel) -> Result<(), String> {
        if self.good.as_ref() == Some(params) {
            return Ok(());
        }
        params.commit(doc, kernel, "Slider").map_err(|e| plain_error(&e))?;
        self.good = Some(params.clone());
        Ok(())
    }

    /// Take back the drag's steps.
    fn roll_back(&self, doc: &mut Document) {
        while doc.history_depth() > self.start && doc.undo() {}
    }

    /// End the drag as one undo step named `step_name`. If `params` won't
    /// rebuild, the last values that did are kept and the error is returned.
    pub fn finish(self, params: &Params, doc: &mut Document, kernel: &OcctKernel, step_name: &str) -> Result<(), String> {
        self.roll_back(doc);
        match params.commit(doc, kernel, step_name) {
            Ok(()) => Ok(()),
            Err(e) => {
                if let Some(good) = &self.good {
                    good.commit(doc, kernel, step_name)?;
                }
                Err(plain_error(&e))
            }
        }
    }

    /// Drop the drag: the part goes back to how it was before it.
    pub fn cancel(self, doc: &mut Document) {
        self.roll_back(doc);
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

// A pasted number-box expression should never consume an unbounded amount
// of memory or recurse until the UI thread runs out of stack.
const MAX_EXPRESSION_TOKENS: usize = 4096;
const MAX_EXPRESSION_DEPTH: usize = 64;

fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

/// Work out a sum like `(40 - wall) / 2` with + − × ÷, brackets and names.
pub fn eval(text: &str, values: &[(String, f64)]) -> Option<f64> {
    let tokens: Vec<char> = text.chars().filter(|c| !c.is_whitespace())
        .take(MAX_EXPRESSION_TOKENS + 1).collect();
    if tokens.len() > MAX_EXPRESSION_TOKENS { return None; }
    let mut at = 0;
    let v = sum(&tokens, &mut at, values, 0)?;
    (at == tokens.len() && v.is_finite()).then_some(v)
}

fn sum(t: &[char], at: &mut usize, values: &[(String, f64)], depth: usize) -> Option<f64> {
    let mut v = product(t, at, values, depth)?;
    while let Some(&op) = t.get(*at) {
        if !matches!(op, '+' | '-' | '−') {
            break;
        }
        *at += 1;
        let r = product(t, at, values, depth)?;
        v = finite(if op == '+' { v + r } else { v - r })?;
    }
    Some(v)
}

fn product(t: &[char], at: &mut usize, values: &[(String, f64)], depth: usize) -> Option<f64> {
    let mut v = unary(t, at, values, depth)?;
    while let Some(&op) = t.get(*at) {
        if !matches!(op, '*' | '/' | '×' | '÷') {
            break;
        }
        *at += 1;
        let r = unary(t, at, values, depth)?;
        v = finite(if matches!(op, '*' | '×') { v * r } else { v / r })?;
    }
    Some(v)
}

fn unary(t: &[char], at: &mut usize, values: &[(String, f64)], depth: usize) -> Option<f64> {
    if depth > MAX_EXPRESSION_DEPTH { return None; }
    match t.get(*at)? {
        '-' | '−' => {
            *at += 1;
            Some(-unary(t, at, values, depth + 1)?)
        }
        '+' => {
            *at += 1;
            unary(t, at, values, depth + 1)
        }
        '(' => {
            *at += 1;
            let v = sum(t, at, values, depth + 1)?;
            (t.get(*at) == Some(&')')).then(|| *at += 1)?;
            Some(v)
        }
        c if c.is_ascii_digit() || *c == '.' => {
            let start = *at;
            while t.get(*at).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
                *at += 1;
            }
            t[start..*at].iter().collect::<String>().parse().ok().and_then(finite)
        }
        c if c.is_ascii_alphabetic() || *c == '_' => {
            let start = *at;
            while t.get(*at).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_') {
                *at += 1;
            }
            let name: String = t[start..*at].iter().collect();
            values.iter().find(|(n, _)| *n == name).and_then(|(_, v)| finite(*v))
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
    pending: Option<(String, Params)>,
    grid_draft: Option<Params>,
    grid_job: Option<crate::template_jobs::Job>,
    linked_job: Option<crate::template_jobs::LinkedJob>,
}

impl Panel {
    /// Pending size edits and job receivers belong to the scene they started in.
    /// A restored version may reuse exactly the same body IDs and values.
    pub fn discard_scene_work(&mut self) {
        *self = Self::default();
    }

    /// Workers hold the engine chosen at submission. Cancel their receivers on
    /// an engine switch, but keep unsent editor fields and the document intact.
    pub fn cancel_engine_work(&mut self) -> bool {
        let grid = self.grid_job.take().is_some();
        let linked = self.linked_job.take().is_some();
        if grid {
            self.grid_draft = None;
        }
        if linked {
            self.pending = None;
        }
        if grid || linked {
            self.error = Some("Geometry engine changed. Retry the cancelled size update.".into());
        }
        grid || linked
    }

    pub fn template_busy(&self) -> bool {
        self.grid_job.is_some() || self.linked_job.is_some()
    }

    fn start_change(&mut self, doc: &Document, params: Params, name: String, kernel: &OcctKernel, cache: Option<&crate::template_meshes::TemplateMeshes>) {
        if self.template_busy() {
            self.error = Some("A size update is already running.".into());
            return;
        }
        if crate::gridhaus::is_gridhaus(doc) {
            let job = match cache {
                Some(cache) => crate::template_jobs::Job::start_with_cached(doc, params, name, kernel.engine(), cache),
                None => crate::template_jobs::Job::start(doc, params, name, kernel.engine()),
            };
            match job {
                Ok(job) => { self.grid_job = Some(job); self.error = None; }
                Err(error) => self.error = Some(error),
            }
        } else {
            match crate::template_jobs::LinkedJob::start(doc, params, name, kernel.engine()) {
                Ok(job) => { self.linked_job = Some(job); self.error = None; }
                Err(error) => self.error = Some(error),
            }
        }
    }

    pub fn poll_template(&mut self, doc: &mut Document) -> (Option<crate::template_meshes::Prepared>, Option<String>) {
        if let Some(result) = self.linked_job.as_ref().and_then(|job| job.poll()) {
            let job = self.linked_job.take().unwrap();
            self.pending = None;
            return match result.and_then(|(bodies, meshes)| {
                job.apply(doc, bodies)?;
                Ok(meshes)
            }) {
                Ok(meshes) => { publish(doc); (Some(meshes), None) }
                Err(error) => (None, Some(error)),
            };
        }
        let Some(result) = self.grid_job.as_ref().and_then(|job| job.poll()) else {
            return (None, None);
        };
        let job = self.grid_job.take().unwrap();
        self.grid_draft = None;
        match result.and_then(|(parts, meshes)| {
            job.apply(doc, parts)?;
            Ok(meshes)
        }) {
            Ok(meshes) => { publish(doc); (Some(meshes), None) }
            Err(error) => (None, Some(error)),
        }
    }

    fn gridhaus_ui(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &OcctKernel, params: &Params, cache: &crate::template_meshes::TemplateMeshes) {
        let mut draft = self.grid_draft.clone().unwrap_or_else(|| params.clone());
        let mut submit = false;
        ui.add_enabled_ui(!self.template_busy(), |ui| {
            for item in &params.ui {
                if item.name == "stack_ports" {
                    let mut enabled = draft.ui_value("stack_ports").unwrap_or(0.) == 1.;
                    if ui.checkbox(&mut enabled, &item.label).on_hover_text(&item.help).changed() {
                        draft.set_ui("stack_ports", if enabled { 1. } else { 0. });
                        submit = true;
                    }
                    continue;
                }
                ui.label(&item.label).on_hover_text(&item.help);
                if item.name == "pull" {
                    let mut value = draft.ui_value("pull").unwrap_or(0.) as usize;
                    egui::ComboBox::from_id_source("gridhaus-pull")
                        .selected_text(["Scoop", "Bar", "None"][value.min(2)])
                        .show_ui(ui, |ui| {
                            for (i, label) in ["Scoop", "Bar", "None"].into_iter().enumerate() {
                                submit |= ui.selectable_value(&mut value, i, label).clicked();
                            }
                        });
                    draft.set_ui("pull", value as f64);
                    continue;
                }
                let mut value = draft.ui_value(&item.name).unwrap_or(item.default);
                ui.horizontal(|ui| {
                    let slider = ui.add(egui::Slider::new(&mut value, item.min..=item.max)
                        .step_by(item.step.max(0.001)).show_value(false));
                    let number = ui.add(egui::DragValue::new(&mut value)
                        .clamp_range(item.min..=item.max).speed(item.step.max(0.01)));
                    if slider.changed() || number.changed() {
                        draft.set_ui(&item.name, value);
                    }
                    submit |= slider.drag_stopped() || (slider.changed() && !slider.is_pointer_button_down_on())
                        || number.drag_stopped() || (number.lost_focus() && self.grid_draft.is_some());
                });
            }
            if ui.button("Reset").clicked() {
                draft.reset();
                submit = true;
            }
            if ui.button("Copy current magnet pocket spec").clicked() {
                match crate::gridhaus::magnet_report(doc) {
                    Ok(report) => { ui.output_mut(|out| out.copied_text = report); self.error = None; }
                    Err(error) => self.error = Some(error),
                }
            }
        });
        if submit && draft.lines() != params.lines() {
            match crate::template_jobs::Job::start_with_cached(doc, draft.clone(), "Change GRIDHAUS sizes".into(), kernel.engine(), cache) {
                Ok(job) => { self.grid_job = Some(job); self.error = None; }
                Err(error) => self.error = Some(error),
            }
        }
        self.grid_draft = (draft.lines() != params.lines()).then_some(draft);
        if self.template_busy() {
            ui.label("Building updated parts…");
        }
    }

    fn slider_finish_params<'a>(name: &str, current: &'a Params, pending: Option<&'a (String, Params)>) -> &'a Params {
        pending.filter(|(pending_name, _)| pending_name == name).map_or(current, |(_, params)| params)
    }
    pub fn ui(&mut self, ui: &mut egui::Ui, doc: &mut Document, kernel: &OcctKernel, cache: &crate::template_meshes::TemplateMeshes) {
        let params = Params::read(doc);
        if let Some(template) = params.template.clone() {
            self.template_ui(ui, doc, kernel, &params, template, cache);
        }
        if self.template_busy() { return; }
        ui.label(
            RichText::new("Named sizes. Type a name or a sum (wall*2) in any number box, or link a History step to one so it follows.")
                .weak(),
        );
        let mut change: Option<(Params, String)> = None;
        let mut show_parameters = |ui: &mut egui::Ui| egui::Grid::new("params").num_columns(3).spacing([6., 4.]).show(ui, |ui| {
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
        if params.template.is_some() {
            egui::CollapsingHeader::new("Advanced: all sizes")
                .show(ui, show_parameters);
        } else {
            show_parameters(ui);
        }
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
            self.start_change(doc, p, step, kernel, Some(cache));
        }
        if let Some(e) = &self.error {
            ui.colored_label(Color32::LIGHT_RED, e);
        }
    }

    fn template_ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &OcctKernel,
        params: &Params,
        template: TemplateInfo,
        cache: &crate::template_meshes::TemplateMeshes,
    ) {
        ui.heading(template.title);
        ui.label(template.description);
        ui.add_space(8.);
        if crate::gridhaus::is_gridhaus(doc) {
            self.gridhaus_ui(ui, doc, kernel, params, cache);
            if let Some(error) = &self.error {
                ui.colored_label(Color32::RED, error);
            }
            return;
        }
        if self.template_busy() {
            ui.label("Building updated parts…");
            return;
        }
        let mut changed = None;
        for item in &params.ui {
            ui.label(&item.label).on_hover_text(&item.help);
            ui.horizontal(|ui| {
                let mut value = match &self.editing {
                    Some((name, value)) if *name == item.name => *value,
                    _ => Self::slider_finish_params(&item.name, params, self.pending.as_ref())
                        .ui_value(&item.name).unwrap_or(item.default),
                };
                let slider = ui.add_sized(
                    [ui.available_width() - 100., ui.spacing().interact_size.y],
                    egui::Slider::new(&mut value, item.min..=item.max)
                        .step_by(item.step.max(0.001)).show_value(false),
                ).on_hover_text(&item.help);
                let number = ui.add(egui::DragValue::new(&mut value)
                    .clamp_range(item.min..=item.max).speed(item.step.max(0.01))
                    .suffix(if item.unit == Unit::Count { String::new() } else {
                        format!(" {}", item.unit.suffix())
                    }));
                if slider.changed() {
                    let mut updated = params.clone();
                    value = updated.set_ui(&item.name, value).unwrap_or(value);
                    self.pending = Some((item.name.clone(), updated.clone()));
                    if !slider.is_pointer_button_down_on() && !slider.dragged() {
                        changed = Some((updated, template_step_name(&item.label, value, item.unit)));
                    }
                }
                if slider.drag_stopped() {
                    if let Some((_, updated)) = self.pending.take().filter(|(name, _)| *name == item.name) {
                        changed = Some((updated, template_step_name(&item.label, value, item.unit)));
                    }
                }
                if number.changed() {
                    value = item.clamp(value);
                    self.editing = Some((item.name.clone(), value));
                }
                if number.lost_focus() || number.drag_stopped() {
                    if let Some((name, value)) = self.editing.take().filter(|(name, _)| *name == item.name) {
                        let mut updated = params.clone();
                        updated.set_ui(&name, value);
                        changed = Some((updated, template_step_name(&item.label, value, item.unit)));
                    }
                }
            });
        }
        if ui.button("Reset").clicked() {
            let mut reset = params.clone();
            reset.reset();
            changed = Some((reset, "Reset template sizes".into()));
        }
        if let Some((updated, name)) = changed {
            self.pending = None;
            self.start_change(doc, updated, name, kernel, Some(cache));
        }
        if let Some(error) = &self.error {
            ui.colored_label(Color32::RED, error);
        }
    }
}

fn trimmed(v: f64) -> String {
    let t = format!("{v:.6}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn template_step_name(label: &str, value: f64, unit: Unit) -> String {
    if unit == Unit::Count {
        format!("{label} = {}", trimmed(value))
    } else {
        format!("{label} = {} {}", trimmed(value), unit.suffix())
    }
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
    fn number_boxes_reject_invalid_intermediate_values_and_accept_math_symbols() {
        let values = [("wall".to_owned(), 2.), ("huge".to_owned(), f64::MAX),
            ("broken".to_owned(), f64::INFINITY)];
        assert_eq!(eval("(40 − wall) ÷ 2 × 3", &values), Some(57.));
        assert_eq!(eval("1/(1/0)", &values), None);
        assert_eq!(eval("1/(huge*huge)", &values), None);
        assert_eq!(eval("1/broken", &values), None);
        assert_eq!(parse("(40 − 2) ÷ 2 mm"), Some(19.));
        assert_eq!(parse("1/(1/0) mm"), None);
    }

    #[test]
    fn deeply_nested_and_oversized_number_box_expressions_are_refused() {
        let nested = |n: usize| format!("{}2{}", "(".repeat(n), ")".repeat(n));
        assert_eq!(eval(&nested(MAX_EXPRESSION_DEPTH), &[]), Some(2.));
        assert_eq!(eval(&nested(MAX_EXPRESSION_DEPTH + 1), &[]), None);
        assert_eq!(eval(&format!("{}2", "-".repeat(MAX_EXPRESSION_DEPTH + 1)), &[]), None);
        let long_sum = format!("{}1", "1+".repeat(MAX_EXPRESSION_TOKENS));
        assert_eq!(eval(&long_sum, &[]), None);
        assert_eq!(eval("2 + (3 * -(4 - 5))", &[]), Some(5.));
    }

    #[test]
    fn gridhaus_magnet_spec_copy_matches_current_carcass_or_refuses_modified_recipe() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = OcctKernel::with_engine(engine);
            let mut doc = crate::gridhaus::template();
            let old_params: Vec<_> = doc.params().iter().filter(|line| !["stack_ports","magnet_diameter","magnet_depth"].iter().any(|name| line.contains(name))).cloned().collect();
            doc.set_params(old_params.clone());
            let history = doc.history_depth();
            let old = doc.bodies().to_vec();
            let legacy = crate::gridhaus::magnet_report(&doc).unwrap();
            assert!(legacy.contains("Side sockets: 4\nTop/bottom sockets: 0\nTotal sockets: 4"));
            assert!(legacy.contains("Pocket diameter: 6.3 mm\nBlind depth: 4.2 mm"));
            assert_eq!(doc.params(),old_params); assert_eq!(doc.bodies(),old); assert_eq!(doc.history_depth(),history);
            let mut params = Params::read(&doc);
            params.set_ui("width",240.); params.set_ui("height",160.); params.set_ui("stack_ports",1.);
            params.set_ui("magnet_diameter",6.1); params.set_ui("magnet_depth",3.2);
            params.commit(&mut doc,&kernel,"Configure pockets").unwrap();
            let actual = kernel.evaluate(&doc.bodies()[0]);
            let actual = actual.as_ref().as_ref().unwrap();
            let cylinders = actual.facts.cylinders.iter().filter(|c| (c.radius-3.05).abs()<1e-6);
            assert_eq!(cylinders.clone().filter(|c| c.dx.abs()>0.99).count(),8);
            assert_eq!(cylinders.filter(|c| c.dz.abs()>0.99).count(),8);
            let report = crate::gridhaus::magnet_report(&doc).unwrap();
            assert!(report.contains("Side sockets: 8\nTop/bottom sockets: 8\nTotal sockets: 16"));
            assert!(report.contains("Pocket diameter: 6.1 mm\nBlind depth: 3.2 mm\nMagnets if filling one per socket: 16"));
            let cache = crate::template_meshes::TemplateMeshes::default();
            let mut panel = Panel::default(); let ctx = egui::Context::default();
            let frame = |panel:&mut Panel,doc:&Document,events| ctx.run(egui::RawInput {
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(900.,700.))), events,..Default::default()
            }, |ctx| egui::CentralPanel::default().show(ctx,|ui| panel.gridhaus_ui(ui,doc,&kernel,&Params::read(doc),&cache)).inner);
            fn find(shape:&egui::Shape)->Option<egui::Pos2> {match shape {
                egui::Shape::Text(t) if t.galley.job.text=="Copy current magnet pocket spec" => Some(t.pos+t.galley.size()/2.),
                egui::Shape::Vec(s)=>s.iter().find_map(find),_=>None,
            }}
            let click = |panel:&mut Panel,doc:&Document| {
                let out=frame(panel,doc,vec![]); let pos=out.shapes.iter().find_map(|s|find(&s.shape)).unwrap();
                let press=|pressed|egui::Event::PointerButton{pos,pressed,button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
                frame(panel,doc,vec![egui::Event::PointerMoved(pos),press(true)]);
                frame(panel,doc,vec![press(false)]).platform_output.copied_text
            };
            let count=kernel.cached_shapes(); let history=doc.history_depth(); let before=doc.bodies().to_vec(); let lines=doc.params().to_vec();
            assert_eq!(click(&mut panel,&doc),report);
            assert_eq!(kernel.cached_shapes(),count); assert_eq!(doc.history_depth(),history); assert_eq!(doc.bodies(),before); assert_eq!(doc.params(),lines);
            let id=doc.id_at(0).unwrap();
            doc.modify(id,before[0].moved(&cad_model::Motion::translation([1.,0.,0.])).unwrap()).unwrap();
            let changed=doc.history_depth();
            assert!(click(&mut panel,&doc).is_empty()); assert!(panel.error.as_deref().unwrap().contains("changed outside"));
            assert_eq!(doc.history_depth(),changed);
            assert!(doc.undo()); assert_eq!(click(&mut panel,&doc),report);
            let mut info=doc.body_info(id); info.name="Renamed carcass".into(); doc.set_body_info(id,info);
            assert!(click(&mut panel,&doc).is_empty()); assert!(panel.error.as_deref().unwrap().contains("missing, renamed, or duplicated"));
        }
    }

    #[test]
    fn legacy_gridhaus_stack_checkbox_builds_same_geometry_as_sync_and_is_one_undo() {
        use std::time::{Duration, Instant};
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = OcctKernel::with_engine(engine);
            let mut doc = crate::gridhaus::template();
            let raw_params: Vec<_> = doc.params().iter().filter(|line| !["stack_ports", "magnet_diameter", "magnet_depth"].iter().any(|name| line.contains(name))).cloned().collect();
            doc.set_params(raw_params.clone());
            let extra = doc.add_all(vec![Body::new([150., 0., 0.], [2.; 3]).unwrap()])[0];
            let mut info = doc.body_info(extra);
            info.name = "GRIDHAUS drawer prototype".into();
            info.visible = false;
            doc.set_body_info(extra, info.clone());
            let old = doc.bodies().to_vec();
            let ids: Vec<_> = doc.ids().collect();
            let old_anim = doc.animation().clone();
            let history = doc.history_depth();
            let current = Params::read(&doc);
            assert_eq!(current.ui_value("stack_ports"), Some(0.));
            assert_eq!(current.ui_value("magnet_diameter"), Some(6.3));
            assert_eq!(current.ui_value("magnet_depth"), Some(4.2));
            assert_eq!(doc.params(), raw_params);
            assert_eq!(doc.history_depth(), history);
            assert_eq!(doc.bodies(), old);
            let mut bytes = Vec::new();
            cad_io::encode(&doc, &mut bytes).unwrap();
            let mut sync = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
            assert_eq!(sync.params(), raw_params);
            let mut desired = Params::read(&sync);
            desired.set_ui("stack_ports", 1.);
            desired.commit(&mut sync, &kernel, "Stack ports").unwrap();
            let mut cache = crate::template_meshes::TemplateMeshes::default();
            cache.install(old.iter().map(|body| {
                let exact = kernel.evaluate(body);
                (body.clone(), (*exact.as_ref().as_ref().unwrap().mesh.mesh).clone())
            }).collect());
            let ctx = egui::Context::default();
            let mut panel = Panel::default();
            let frame = |panel: &mut Panel, doc: &Document, events| ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 700.))), events, ..Default::default()
            }, |ctx| egui::CentralPanel::default().show(ctx, |ui| panel.gridhaus_ui(ui, doc, &kernel, &Params::read(doc), &cache)).inner);
            fn find(shape: &egui::Shape) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.job.text == "Stack magnet ports" => Some(t.pos + t.galley.size() / 2.),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
                    _ => None,
                }
            }
            let output = frame(&mut panel, &doc, vec![]);
            let pos = output.shapes.iter().find_map(|s| find(&s.shape)).unwrap();
            let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(&mut panel, &doc, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(&mut panel, &doc, vec![press(false)]);
            assert!(panel.template_busy());
            assert_eq!(doc.bodies(), old);
            assert_eq!(doc.params(), raw_params);
            let deadline = Instant::now() + Duration::from_secs(60);
            let prepared = loop {
                let (prepared, error) = panel.poll_template(&mut doc);
                assert!(error.is_none(), "{error:?}");
                if let Some(prepared) = prepared { break prepared; }
                assert!(Instant::now() < deadline, "worker timed out");
                std::thread::sleep(Duration::from_millis(10));
            };
            assert_eq!(prepared.len(), 1, "only carcass changes");
            assert_eq!(prepared[0].0, doc.bodies()[0]);
            assert!(!panel.template_busy());
            assert_eq!(doc.bodies(), sync.bodies());
            assert_eq!(doc.params(), sync.params());
            assert_eq!(doc.animation(), &old_anim);
            assert_eq!(doc.ids().collect::<Vec<_>>(), ids);
            assert_eq!(doc.body_info(extra), info);
            assert_eq!(doc.bodies()[1..], old[1..]);
            assert_eq!(doc.history_depth(), history + 1);
            let changed = doc.bodies().to_vec();
            assert!(doc.undo());
            assert_eq!(doc.bodies(), old);
            assert_eq!(doc.params(), raw_params);
            assert_eq!(Params::read(&doc).ui_value("stack_ports"), Some(0.));
            assert_eq!(doc.ids().collect::<Vec<_>>(), ids);
            assert_eq!(doc.body_info(extra), info);
            assert!(doc.redo());
            assert_eq!(doc.bodies(), changed);
            assert_eq!(Params::read(&doc).ui_value("stack_ports"), Some(1.));
            let mut bytes = Vec::new();
            cad_io::encode(&doc, &mut bytes).unwrap();
            let roundtrip = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
            assert_eq!(roundtrip.bodies(), doc.bodies());
            assert_eq!(roundtrip.params(), doc.params());
        }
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

    fn plate(body: usize) -> Vec<String> {
        vec![
            r"template | Mounting plate | Four holes. Fits \#8 screws \| M4\nSecond line, C:\\parts".to_owned(),
            "value width 80".to_owned(),
            "value hole 4".to_owned(),
            format!("link hole #{body} step 0"),
            "ui width 4 20 0.5 cm 8 | Width | How wide the plate is".to_owned(),
            "ui hole 3 8 0.5 mm 4 | Hole size".to_owned(),
            "constraint horizontal 3".to_owned(),
        ]
    }

    #[test]
    fn template_lines_round_trip_exactly() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [30., 30., 5.]).unwrap());
        let body = doc.ids().next().unwrap().number();
        doc.set_params(plate(body));
        let p = Params::read(&doc);
        let info = p.template.as_ref().unwrap();
        assert_eq!(info.title, "Mounting plate");
        assert_eq!(info.description, "Four holes. Fits #8 screws | M4\nSecond line, C:\\parts");
        assert_eq!(p.ui.len(), 2);
        let w = p.ui_param("width").unwrap();
        assert_eq!((w.min, w.max, w.step, w.unit, w.default), (4., 20., 0.5, Unit::Cm, 8.));
        assert_eq!((w.label.as_str(), w.help.as_str()), ("Width", "How wide the plate is"));
        assert_eq!(p.ui_param("hole").unwrap().help, "");
        assert_eq!(p.lines(), plate(body));
        // And through a saved file.
        let mut text = Vec::new();
        cad_io::encode(&doc, &mut text).unwrap();
        let loaded = cad_io::decode(std::str::from_utf8(&text).unwrap()).unwrap();
        assert_eq!(Params::read(&loaded), p);
    }

    #[test]
    fn old_builds_cannot_mistake_template_text_for_a_body() {
        // Builds before templates rewrite every `#3`-style word as a body number
        // when saving, and drop the line if there's no such body.
        let p = Params {
            template: Some(TemplateInfo { title: "Plate #2".into(), description: "Fits #8 | #10 screws".into() }),
            ..Params::default()
        };
        for line in p.lines() {
            for word in line.split_whitespace() {
                assert!(word.strip_prefix('#').map(str::parse::<usize>).is_none_or(|n| n.is_err()), "{line}");
            }
        }
        let mut doc = Document::default();
        doc.set_params(p.lines());
        assert_eq!(Params::read(&doc), p);
    }

    #[test]
    fn hand_written_lines_are_tidied_and_bad_ones_kept_as_they_are() {
        let mut doc = Document::default();
        let bad = [
            "ui width 50 10 1 mm 20 | Width",  // min above max
            "ui depth 1 10 1 furlongs 2 | Depth", // unknown unit
            "ui wall 1 10 1 mm 20 | Wall",     // default outside the range
            r"ui lid 1 10 1 mm 2 | Lid \q",   // bad escape
            "ui gap 1 10 1 mm 2",             // no label
        ];
        let mut lines: Vec<String> = bad.iter().map(|l| (*l).to_owned()).collect();
        lines.push("ui  height   10.0 40 5 mm 20 |  Height  ".to_owned());
        doc.set_params(lines);
        let p = Params::read(&doc);
        assert_eq!(p.ui.len(), 1);
        assert_eq!(p.lines(), [vec!["ui height 10 40 5 mm 20 | Height".to_owned()], bad.iter().map(|l| (*l).to_owned()).collect()].concat());
    }

    #[test]
    fn sliders_clamp_snap_and_convert_units() {
        let mut doc = Document::default();
        doc.set_params(plate(0));
        let mut p = Params::read(&doc);
        assert_eq!(p.ui_value("width"), Some(8.));
        assert_eq!(p.set_ui("width", 35.), Some(20.));
        assert_eq!(p.value("width"), Some(200.));
        assert_eq!(p.set_ui("width", 1.), Some(4.));
        assert_eq!(p.set_ui("width", 12.26), Some(12.5));
        assert_eq!(p.value("width"), Some(125.));
        assert_eq!(p.set_ui("width", f64::NAN), Some(8.));
        assert_eq!(p.set_ui("width", 0.1 + 0.2 + 10.), Some(10.5));
        assert_eq!(p.set_ui("nope", 1.), None);
        let inch = UiParam { name: "w".into(), min: 0., max: 10., step: 0., unit: Unit::In, default: 1., label: "W".into(), help: String::new() };
        assert_eq!(inch.clamp(2.345), 2.345);
        assert_eq!(inch.stored(2.), 50.8);
        assert_eq!(inch.shown(50.8), 2.);
        // A slider with no value line yet starts at its default and adds one.
        let mut q = Params::default();
        q.ui.push(inch);
        assert_eq!(q.ui_value("w"), Some(1.));
        q.set_ui("w", 3.);
        assert_eq!(q.value("w"), Some(76.2));
        q.reset();
        assert_eq!(q.value("w"), Some(25.4));
    }

    /// A 20 × 20 × 8 block with a rounded vertical edge, its radius on a slider.
    fn rounded_block() -> (Document, OcctKernel) {
        let kernel = OcctKernel::default();
        let fillet = Feature::Fillet { start: [20., 0., 0.], end: [20., 0., 8.], radius: 2. };
        let block = Body::extrude_rectangle([0.; 3], 20., 20., 8.).unwrap().with_feature(fillet).unwrap();
        let mut doc = Document::from_bodies(vec![block]);
        let id = doc.ids().next().unwrap();
        doc.set_params(vec![
            "value round 2".into(),
            format!("link round #{} step 0", id.number()),
            "ui round 0.5 40 0.5 mm 2 | Corner | How round the corner is".into(),
        ]);
        (doc, kernel)
    }

    fn radius(doc: &Document) -> f64 {
        match doc.bodies()[0].features()[0] {
            Feature::Fillet { radius, .. } => radius,
            _ => unreachable!(),
        }
    }

    #[test]
    fn restored_version_discards_pending_size_work_even_when_recipe_matches() {
        let (doc, kernel) = rounded_block();
        let id = doc.id_at(0).unwrap();
        // A saved version with the same geometry, parameters and IDs but a
        // different body name passes the background geometry equality guard.
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let mut restored = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        let mut info = restored.body_info(id);
        info.name = "Restored version".into();
        restored.set_body_info(id, info);
        assert_eq!(restored.bodies(), doc.bodies());
        assert_eq!(restored.params(), doc.params());
        assert_eq!(restored.ids().collect::<Vec<_>>(), doc.ids().collect::<Vec<_>>());
        let mut requested = Params::read(&doc);
        requested.set_ui("round", 3.5);

        // Demonstrate the old behaviour with a real linked worker: the result
        // applies to the replacement, despite the user choosing the old version.
        let mut unsafe_panel = Panel::default();
        unsafe_panel.start_change(&doc, requested.clone(), "Corner".into(), &kernel, None);
        unsafe_panel.linked_job.as_mut().unwrap().queue_ready_result_for_test();
        let mut accidental = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        accidental.set_body_info(id, restored.body_info(id));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while unsafe_panel.template_busy() {
            let (_, error) = unsafe_panel.poll_template(&mut accidental);
            assert!(error.is_none(), "{error:?}");
            assert!(std::time::Instant::now() < deadline, "size worker timed out");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(radius(&accidental), 3.5);

        let mut panel = Panel::default();
        panel.start_change(&doc, requested.clone(), "Corner".into(), &kernel, None);
        assert!(panel.template_busy());
        panel.linked_job.as_mut().unwrap().queue_ready_result_for_test();
        panel.editing = Some(("round".into(), 6.));
        panel.pending = Some(("round".into(), requested.clone()));
        panel.grid_draft = Some(requested);
        // History restore now discards the entire old-scene size state.
        panel.discard_scene_work();
        assert!(!panel.template_busy());
        assert!(panel.editing.is_none() && panel.pending.is_none() && panel.grid_draft.is_none());
        let before = restored.history_depth();
        let (meshes, error) = panel.poll_template(&mut restored);
        assert!(meshes.is_none() && error.is_none());
        assert_eq!(radius(&restored), 2.);
        assert_eq!(restored.history_depth(), before);
        assert_eq!(restored.body_info(id).name, "Restored version");
    }

    #[test]
    fn engine_change_discards_ready_size_jobs_but_preserves_unsent_fields() {
        let (mut doc, kernel) = rounded_block();
        let mut requested = Params::read(&doc);
        requested.set_ui("round", 3.5);
        let mut panel = Panel::default();
        panel.start_change(&doc, requested.clone(), "Corner".into(), &kernel, None);
        panel.linked_job.as_mut().unwrap().queue_ready_result_for_test();
        panel.new_name = "unsent_size".into();
        panel.new_value = 7.;
        panel.editing = Some(("round".into(), 6.));
        panel.pending = Some(("round".into(), requested));
        let before = doc.history_depth();
        assert!(panel.cancel_engine_work());
        assert!(!panel.template_busy() && panel.pending.is_none());
        assert_eq!(panel.editing, Some(("round".into(), 6.)));
        assert_eq!((&panel.new_name[..], panel.new_value), ("unsent_size", 7.));
        assert!(panel.error.as_deref().unwrap().contains("Retry"));
        let (meshes, error) = panel.poll_template(&mut doc);
        assert!(meshes.is_none() && error.is_none());
        assert_eq!(radius(&doc), 2.);
        assert_eq!(doc.history_depth(), before);

        let mut grid = crate::gridhaus::template();
        let old = grid.bodies().to_vec();
        let before = grid.history_depth();
        let mut cache = crate::template_meshes::TemplateMeshes::default();
        cache.install(grid.bodies().iter().map(|body| {
            let exact = kernel.evaluate(body);
            (body.clone(), (*exact.as_ref().as_ref().unwrap().mesh.mesh).clone())
        }).collect());
        let mut requested = Params::read(&grid);
        requested.set_ui("open", 0.5);
        let mut panel = Panel::default();
        panel.grid_draft = Some(requested.clone());
        panel.start_change(&grid, requested, "Open".into(), &kernel, Some(&cache));
        assert!(panel.template_busy());
        assert!(panel.cancel_engine_work());
        assert!(panel.grid_draft.is_none());
        let (meshes, error) = panel.poll_template(&mut grid);
        assert!(meshes.is_none() && error.is_none());
        assert_eq!(grid.bodies(), old.as_slice());
        assert_eq!(grid.history_depth(), before);
        let mut unsent_draft = Params::read(&grid);
        unsent_draft.set_ui("open", 0.25);
        panel.grid_draft = Some(unsent_draft);
        assert!(!panel.cancel_engine_work());
        assert_eq!(panel.grid_draft.unwrap().ui_value("open"), Some(0.25));
    }

    #[test]
    fn pending_slider_value_is_used_when_drag_finishes() {
        let (doc, _) = rounded_block();
        let current = Params::read(&doc);
        let mut pending = current.clone();
        pending.set_ui("round", 4.);
        let entry = ("round".to_owned(), pending);
        assert_eq!(Panel::slider_finish_params("round", &current, Some(&entry)).ui_value("round"), Some(4.));
        assert_eq!(Panel::slider_finish_params("other", &current, Some(&entry)).ui_value("round"), Some(2.));
    }

    #[test]
    fn a_drag_with_pending_updates_finishes_at_the_final_value_in_one_step() {
        let (mut doc, kernel) = rounded_block();
        let depth = doc.history_depth();
        let mut drag = LiveEdit::begin(&doc);
        let mut pending = Params::read(&doc);
        pending.set_ui("round", 2.5);
        drag.update(&pending, &mut doc, &kernel).unwrap();
        for value in [3., 3.5, 4.] {
            pending.set_ui("round", value);
        }
        drag.update(&pending, &mut doc, &kernel).unwrap();
        drag.finish(&pending, &mut doc, &kernel, "Corner = 4 mm").unwrap();
        assert_eq!(radius(&doc), 4.);
        assert_eq!(doc.history_depth(), depth + 1);
        assert!(doc.undo());
        assert_eq!(radius(&doc), 2.);
    }

    #[test]
    fn a_number_box_style_commit_is_one_undo_step() {
        let (mut doc, kernel) = rounded_block();
        let depth = doc.history_depth();
        let mut params = Params::read(&doc);
        params.set_ui("round", 3.5);
        params.commit(&mut doc, &kernel, "Corner = 3.5 mm").unwrap();
        assert_eq!(radius(&doc), 3.5);
        assert_eq!(doc.history_depth(), depth + 1);
        assert!(doc.undo());
        assert_eq!(radius(&doc), 2.);
    }

    #[test]
    fn a_slider_drag_rebuilds_live_and_leaves_one_undo_step() {
        let (mut doc, kernel) = rounded_block();
        let depth = doc.history_depth();
        let mut drag = LiveEdit::begin(&doc);
        let mut p = Params::read(&doc);
        for r in [2.5, 3., 3.5, 4.] {
            p.set_ui("round", r);
            drag.update(&p, &mut doc, &kernel).unwrap();
            assert_eq!(radius(&doc), r, "the part follows the slider while dragging");
        }
        drag.finish(&p, &mut doc, &kernel, "Corner = 4 mm").unwrap();
        assert_eq!(doc.history_depth(), depth + 1);
        assert_eq!(radius(&doc), 4.);
        assert_eq!(Params::read(&doc).value("round"), Some(4.));
        assert!(doc.undo());
        assert_eq!(radius(&doc), 2.);
        assert_eq!(Params::read(&doc).value("round"), Some(2.));
        // Reset goes back to the template's default, as one step too.
        assert!(doc.redo());
        let mut p = Params::read(&doc);
        p.reset();
        p.commit(&mut doc, &kernel, "Reset").unwrap();
        assert_eq!(radius(&doc), 2.);
        assert_eq!(doc.history_depth(), depth + 2);
    }

    #[test]
    fn a_size_that_wont_build_keeps_the_last_good_one() {
        let (mut doc, kernel) = rounded_block();
        let depth = doc.history_depth();
        let mut drag = LiveEdit::begin(&doc);
        let mut p = Params::read(&doc);
        p.set_ui("round", 3.);
        drag.update(&p, &mut doc, &kernel).unwrap();
        // A 40 mm round on a 20 mm block can't be made.
        p.set_ui("round", 40.);
        let error = drag.update(&p, &mut doc, &kernel).unwrap_err();
        assert!(error.starts_with("The part can't be made at that size"), "{error}");
        assert_eq!(radius(&doc), 3.);
        let error = drag.finish(&p, &mut doc, &kernel, "Corner").unwrap_err();
        assert!(error.contains("last size that worked"), "{error}");
        assert_eq!(radius(&doc), 3.);
        assert_eq!(Params::read(&doc).value("round"), Some(3.));
        assert_eq!(doc.history_depth(), depth + 1);
        // A drag that's cancelled leaves nothing behind.
        let mut drag = LiveEdit::begin(&doc);
        p.set_ui("round", 5.);
        drag.update(&p, &mut doc, &kernel).unwrap();
        drag.cancel(&mut doc);
        assert_eq!(radius(&doc), 3.);
        assert_eq!(doc.history_depth(), depth + 1);
    }

    #[test]
    fn a_scene_without_sliders_reads_back_unchanged() {
        let lines: Vec<String> =
            ["value wall 2", "value hole 3.5", "link hole #4 step 1", "constraint parallel 3 5"].map(String::from).to_vec();
        let mut doc = Document::default();
        doc.set_params(lines.clone());
        let p = Params::read(&doc);
        assert!(p.template.is_none() && p.ui.is_empty());
        assert_eq!(p.lines(), lines);
    }

    #[test]
    fn other_lines_survive() {
        let mut doc = Document::default();
        doc.set_params(vec!["value a 1".into(), "constraint horizontal 3".into()]);
        let p = Params::read(&doc);
        assert_eq!(p.lines(), vec!["value a 1".to_owned(), "constraint horizontal 3".to_owned()]);
    }
}
