//! Inspector groups: every Inspector section belongs to one ordered, collapsible
//! group. `SECTIONS` is the single table to edit when a section is added or moved.
//! Open/closed and pinned state is saved in `inspector.txt` in the app data folder,
//! one line per group, for example `Print open` or `Shape closed pinned`.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Shape,
    SizePosition,
    Print,
    Electronics,
    Analysis,
    Other,
}

/// Display order of the groups.
pub const GROUPS: [Group; 6] = [
    Group::Shape,
    Group::SizePosition,
    Group::Print,
    Group::Electronics,
    Group::Analysis,
    Group::Other,
];

impl Group {
    pub fn name(self) -> &'static str {
        match self {
            Group::Shape => "Shape",
            Group::SizePosition => "Size & position",
            Group::Print => "Print",
            Group::Electronics => "Electronics",
            Group::Analysis => "Analysis",
            Group::Other => "Other",
        }
    }

    /// The word used in inspector.txt (no spaces).
    fn key(self) -> &'static str {
        match self {
            Group::SizePosition => "Size",
            other => other.name(),
        }
    }

    fn default_open(self) -> bool {
        matches!(self, Group::Shape | Group::SizePosition)
    }
}

/// Every section the Inspector can draw.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Align,
    Size,
    Measurements,
    Gear,
    Text,
    Mold,
    BatteryHolder,
    CableClips,
    MeasuredScale,
    History,
    Texture,
    TemplateSizes,
}

/// Lines in a section which are only shown at Full detail. The section's
/// primary controls remain visible in Simple, so every command stays reachable.
pub const FULL_ONLY: &[(Section, &[&str])] = &[
    (Section::Measurements, &["balance point", "face counts", "face area"]),
    (Section::Texture, &["texture depth"]),
];

pub fn full_only(section: Section, line: &str) -> bool {
    FULL_ONLY.iter().any(|(owner, lines)| *owner == section && lines.contains(&line))
}

pub fn header(group: Group, open: bool, count: usize) -> String {
    let arrow = if open { "▾" } else { "▸" };
    let count = if open { String::new() } else { format!(" · {count}") };
    format!("{arrow} {}{count}", group.name())
}

#[cfg(test)]
pub const ALL_SECTIONS: [Section; 12] = [
    Section::Align,
    Section::Size,
    Section::Measurements,
    Section::Gear,
    Section::Text,
    Section::Mold,
    Section::BatteryHolder,
    Section::CableClips,
    Section::MeasuredScale,
    Section::History,
    Section::Texture,
    Section::TemplateSizes,
];

/// The one place that says which group each section lives in (in order).
pub const SECTIONS: &[(Section, Group)] = &[
    (Section::Gear, Group::Shape),
    (Section::Text, Group::Shape),
    (Section::TemplateSizes, Group::Shape),
    (Section::Align, Group::SizePosition),
    (Section::Size, Group::SizePosition),
    (Section::MeasuredScale, Group::SizePosition),
    (Section::Mold, Group::Print),
    (Section::Texture, Group::Print),
    (Section::BatteryHolder, Group::Electronics),
    (Section::CableClips, Group::Electronics),
    (Section::Measurements, Group::Analysis),
    (Section::History, Group::Other),
];

pub fn sections_in(group: Group) -> impl Iterator<Item = Section> {
    SECTIONS.iter().filter(move |(_, g)| *g == group).map(|&(s, _)| s)
}

/// What is selected, so groups with nothing to show can be hidden.
#[derive(Clone, Copy, Default)]
pub struct Context {
    pub bodies: usize,
    pub template_sizes: usize,
}

pub fn section_applies(section: Section, cx: Context) -> bool {
    match section {
        Section::Align => cx.bodies >= 2,
        Section::Gear | Section::BatteryHolder | Section::CableClips => true,
        Section::Size | Section::Measurements | Section::History => cx.bodies >= 1,
        Section::Texture => cx.bodies == 1,
        Section::TemplateSizes => cx.template_sizes > 0,
        Section::Text | Section::Mold | Section::MeasuredScale => cx.bodies == 1,
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Layout {
    open: [bool; 6],
    pinned: [bool; 6],
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            open: GROUPS.map(Group::default_open),
            pinned: [false; 6],
        }
    }
}

fn slot(group: Group) -> usize {
    GROUPS.iter().position(|&g| g == group).unwrap_or(0)
}

impl Layout {
    pub fn is_open(&self, group: Group) -> bool {
        self.open[slot(group)]
    }
    pub fn is_pinned(&self, group: Group) -> bool {
        self.pinned[slot(group)]
    }
    pub fn set_open(&mut self, group: Group, open: bool) {
        self.open[slot(group)] = open;
    }
    pub fn set_pinned(&mut self, group: Group, pinned: bool) {
        self.pinned[slot(group)] = pinned;
    }
    pub fn expand_all(&mut self) {
        self.open = [true; 6];
    }
    pub fn collapse_all(&mut self) {
        self.open = [false; 6];
    }
    /// Back to the starting layout (also unpins).
    pub fn reset(&mut self) {
        *self = Layout::default();
    }

    /// Groups to show, in order: those with something for this selection, plus pinned ones.
    pub fn visible(&self, cx: Context) -> Vec<Group> {
        GROUPS
            .into_iter()
            .filter(|&g| self.is_pinned(g) || sections_in(g).any(|s| section_applies(s, cx)))
            .collect()
    }

    pub fn format(&self) -> String {
        GROUPS
            .into_iter()
            .map(|g| {
                format!(
                    "{} {}{}\n",
                    g.key(),
                    if self.is_open(g) { "open" } else { "closed" },
                    if self.is_pinned(g) { " pinned" } else { "" }
                )
            })
            .collect()
    }

    /// A missing group keeps its default; any line that doesn't make sense means
    /// the whole file is ignored and the defaults are used.
    pub fn parse(text: &str) -> Layout {
        Self::try_parse(text).unwrap_or_default()
    }

    fn try_parse(text: &str) -> Option<Layout> {
        let mut layout = Layout::default();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let mut words = line.split_whitespace();
            let key = words.next()?;
            let group = GROUPS.into_iter().find(|g| g.key() == key)?;
            let open = match words.next()? {
                "open" => true,
                "closed" => false,
                _ => return None,
            };
            let pinned = match words.next() {
                None => false,
                Some("pinned") => true,
                Some(_) => return None,
            };
            if words.next().is_some() {
                return None;
            }
            layout.set_open(group, open);
            layout.set_pinned(group, pinned);
        }
        Some(layout)
    }

    fn file() -> std::path::PathBuf {
        crate::recovery::application_data().join("inspector.txt")
    }

    pub fn load() -> Layout {
        std::fs::read_to_string(Self::file())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, self.format());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_section_is_in_exactly_one_group() {
        for section in ALL_SECTIONS {
            let n = SECTIONS.iter().filter(|(s, _)| *s == section).count();
            assert_eq!(n, 1, "{section:?} must be assigned to exactly one group");
        }
        assert_eq!(SECTIONS.len(), ALL_SECTIONS.len());
    }

    #[test]
    fn round_trip() {
        let mut l = Layout::default();
        l.set_open(Group::Print, true);
        l.set_open(Group::Shape, false);
        l.set_pinned(Group::Analysis, true);
        assert_eq!(Layout::parse(&l.format()), l);
        assert!(l.format().contains("Print open\n"));
    }

    #[test]
    fn garbled_or_missing_gives_defaults() {
        let d = Layout::default();
        assert!(d.is_open(Group::Shape) && d.is_open(Group::SizePosition));
        assert!(!d.is_open(Group::Print) && !d.is_open(Group::Other));
        assert_eq!(Layout::parse(""), d);
        assert_eq!(Layout::parse("Print maybe\n"), d);
        assert_eq!(Layout::parse("Print open\n\u{1}garbage\n"), d);
        assert_eq!(Layout::parse("Nope open"), d);
        assert_eq!(Layout::parse("Print open pinned extra"), d);
    }

    #[test]
    fn context_hides_empty_groups_and_pin_keeps_one() {
        let mut l = Layout::default();
        let none = Context { bodies: 0, ..Context::default() };
        assert_eq!(
            l.visible(none),
            vec![Group::Shape, Group::Electronics],
            "only the always-on generators show with nothing selected"
        );
        let one = Context { bodies: 1, ..Context::default() };
        assert!(l.visible(one).contains(&Group::Print));
        l.set_pinned(Group::Print, true);
        assert!(l.visible(none).contains(&Group::Print));
        assert!(!l.visible(none).contains(&Group::Analysis));
    }

    #[test]
    fn expand_collapse_reset() {
        let mut l = Layout::default();
        l.expand_all();
        assert!(GROUPS.into_iter().all(|g| l.is_open(g)));
        l.collapse_all();
        assert!(GROUPS.into_iter().all(|g| !l.is_open(g)));
        l.set_pinned(Group::Other, true);
        l.reset();
        assert_eq!(l, Layout::default());
    }

    #[test]
    fn full_detail_rules_are_data_driven_and_leave_primary_controls_visible() {
        assert!(full_only(Section::Measurements, "balance point"));
        assert!(!full_only(Section::Measurements, "volume"));
        assert!(!full_only(Section::Size, "dimensions"));
        assert!(full_only(Section::Texture, "texture depth"));
        assert!(!full_only(Section::Texture, "pattern name"));
        assert!(!section_applies(Section::TemplateSizes, Context::default()));
        assert!(section_applies(Section::TemplateSizes, Context { template_sizes: 2, ..Context::default() }));
        assert!(FULL_ONLY.iter().all(|(_, lines)| !lines.is_empty()));
    }

    #[test]
    fn closed_header_shows_section_count_and_open_header_does_not() {
        assert_eq!(header(Group::Print, false, 2), "▸ Print · 2");
        assert_eq!(header(Group::Print, true, 2), "▾ Print");
    }
}
