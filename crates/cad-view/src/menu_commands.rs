//! Commands sent by the native macOS menu.

macro_rules! menu_commands {
    ($($name:ident = $tag:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(i32)]
        pub(crate) enum MenuCommand {
            $($name = $tag),+
        }

        impl MenuCommand {
            pub(crate) fn from_tag(tag: i32) -> Option<Self> {
                match tag {
                    $($tag => Some(Self::$name),)+
                    _ => None,
                }
            }

            #[cfg(test)]
            pub(crate) const TAGS: &'static [(&'static str, i32)] = &[
                $((stringify!($name), $tag)),+
            ];
        }
    };
}

menu_commands! {
    Open = 1,
    Save = 2,
    SaveAs = 3,
    ImportStep = 4,
    ExportStl = 5,
    ExportStep = 6,
    Undo = 7,
    Redo = 8,
    ToggleLayers = 9,
    ToggleInspector = 10,
    ToggleGrid = 11,
    ToggleSnap = 12,
    ResetView = 13,
    ToggleTransparency = 14,
    CommandPalette = 15,
    OpenCura = 16,
    SlicePrint = 17,
    MotionStudio = 18,
    FitCheck = 19,
    Enclosure = 20,
    Animate = 21,
    ExportUsdz = 22,
    Duplicate = 23,
    SaveVersion = 24,
    SelectAll = 25,
    ImportScan = 26,
    Export3mf = 27,
    CustomiseToolbar = 28,
    ExportRender = 29,
    ViewTop = 30,
    ViewBottom = 31,
    ViewFront = 32,
    ViewBack = 33,
    ViewLeft = 34,
    ViewRight = 35,
    ViewIso = 36,
    Orthographic = 37,
    Perspective = 38,
    ImportStl = 39,
    ThemeDark = 40,
    ThemeLight = 41,
    ThemeMidnight = 42,
    ThemeSakura = 43,
    ThemeMatcha = 44,
    ThemeHighContrast = 45,
    ThemeCustom = 46,
    ExportManifest = 56,
    CalmMode = 60,
    DetailSimple = 61,
    DetailFull = 62,
    Settings = 63,
    ResetPanels = 64,
    KeyboardShortcuts = 57,
    EngineOcct = 50,
    EnginePlop = 51,
    ExportPartsReport = 52,
    ShowSchematic = 80,
    ShowBoard = 81,
    ShowDesign = 82,
    Roadmap = 83,
    ShowPrint = 85,
    WhatsNew = 86,
    SurfaceTexture = 87,
    Quit = 90,
}

/// File → Import and File → Export, in menu order. The non-macOS File menu is built from
/// these; the macOS menu (`mac_menu.m`, `recent_menu.rs`) must use the same labels, which a
/// test checks. Scan import and Render PNG are macOS-only or panel-based, so they live only
/// in the native menu.
#[cfg(test)]
pub(crate) const IMPORTS: &[(&str, crate::modeling::Request)] = &[
    ("STEP…", crate::modeling::Request::ImportStep),
    ("STL…", crate::modeling::Request::ImportStl),
    ("DXF as Sketch…", crate::modeling::Request::ImportDxf),
    ("XY CSV as Sketch…", crate::modeling::Request::ImportCsv),
    ("SVG as Sketch…", crate::modeling::Request::ImportSvg),
    ("KiCad Board…", crate::modeling::Request::ImportKicad),
];

#[cfg(test)]
pub(crate) const EXPORTS: &[(&str, crate::modeling::Request)] = &[
    ("STL…", crate::modeling::Request::ExportStl),
    ("3MF…", crate::modeling::Request::Export3mf),
    ("Body Name Manifest…", crate::modeling::Request::ExportManifest),
    ("STEP…", crate::modeling::Request::ExportStep),
    ("USDZ for iPhone AR…", crate::modeling::Request::ExportUsdz),
    ("Face as DXF…", crate::modeling::Request::ExportFaceDxf),
    ("KiCad Board…", crate::modeling::Request::ExportKicad),
    ("Open in Cura", crate::modeling::Request::OpenCura),
    ("Slice & Export…", crate::modeling::Request::SlicePrint),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuRoute {
    Quit,
    Theme,
    OpenSchematic,
    OpenBoard,
    OpenDesign,
    Roadmap,
    WhatsNew,
    ElectronicsFile,
    /// Undo, Redo or Duplicate for the schematic, while not typing.
    ElectronicsEdit,
    SelectText,
    Design,
    Ignore,
}

impl MenuCommand {
    // Theme/workspace/quit actions still work while Electronics owns the window.
    pub(crate) fn route(self, electronics_open: bool, typing: bool) -> MenuRoute {
        use MenuCommand::*;
        match self {
            Quit => MenuRoute::Quit,
            ThemeDark | ThemeLight | ThemeMidnight | ThemeSakura | ThemeMatcha
            | ThemeHighContrast | ThemeCustom => MenuRoute::Theme,
            ShowSchematic => MenuRoute::OpenSchematic,
            ShowBoard => MenuRoute::OpenBoard,
            ShowDesign => MenuRoute::OpenDesign,
            Roadmap => MenuRoute::Roadmap,
            WhatsNew => MenuRoute::WhatsNew,
            Open | Save | SaveAs if electronics_open => MenuRoute::ElectronicsFile,
            Undo | Redo | Duplicate if electronics_open && !typing => MenuRoute::ElectronicsEdit,
            _ if electronics_open => MenuRoute::Ignore,
            SelectAll if typing => MenuRoute::SelectText,
            _ => MenuRoute::Design,
        }
    }

    pub(crate) fn tag(self) -> i32 {
        self as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn each_native_menu_command_has_one_matching_rust_tag_and_registration() {
        let native = include_str!("mac_menu.m");
        let mut native_tags = BTreeMap::new();
        let mut numbers = BTreeSet::new();
        let mut registered = BTreeSet::new();
        for line in native.lines().map(str::trim) {
            if let Some(command) = line.strip_prefix("PlonkMenu") {
                let (name, tag) = command.trim_end_matches(',').split_once(" = ").unwrap();
                let tag = tag.parse::<i32>().unwrap();
                assert!(
                    native_tags.insert(name, tag).is_none(),
                    "duplicate name: {name}"
                );
                assert!(numbers.insert(tag), "duplicate tag: {tag}");
            }
            if line.contains("command(") && line.ends_with(");") {
                let (_, command) = line
                    .rsplit_once(", PlonkMenu")
                    .expect("native registration must use a named menu command");
                let name = command.trim_end_matches(");");
                assert!(registered.insert(name), "registered twice: {name}");
            }
        }

        let rust_tags: BTreeMap<_, _> = MenuCommand::TAGS.iter().copied().collect();
        assert_eq!(rust_tags.len(), MenuCommand::TAGS.len());
        assert_eq!(registered, native_tags.keys().copied().collect());
        assert_eq!(native_tags, rust_tags);
        for &(_, tag) in MenuCommand::TAGS {
            assert_eq!(MenuCommand::from_tag(tag).unwrap().tag(), tag);
        }
        for unused in [0, 47, 79, 84, 91] {
            assert!(MenuCommand::from_tag(unused).is_none(), "{unused}");
        }
    }

    #[test]
    fn file_menu_table_matches_the_native_menu_labels() {
        let native = [include_str!("mac_menu.m"), include_str!("recent_menu.rs")].concat();
        for (label, _) in IMPORTS.iter().chain(EXPORTS) {
            assert!(native.contains(&format!("\"{label}\"")) || native.contains(&format!("@\"{label}\"")), "{label}");
        }
        assert!(native.contains("submenu(file, @\"Import\")"));
        assert!(native.contains("submenu(file, @\"Export\")"));
    }

    #[test]
    fn menu_routing_preserves_workspace_and_text_focus_priority() {
        for &(_, tag) in MenuCommand::TAGS {
            let command = MenuCommand::from_tag(tag).unwrap();
            for electronics in [false, true] {
                for typing in [false, true] {
                    let expected = match tag {
                        90 => MenuRoute::Quit,
                        40..=46 => MenuRoute::Theme,
                        80 => MenuRoute::OpenSchematic,
                        81 => MenuRoute::OpenBoard,
                        82 => MenuRoute::OpenDesign,
                        83 => MenuRoute::Roadmap,
                        86 => MenuRoute::WhatsNew,
                        1..=3 if electronics => MenuRoute::ElectronicsFile,
                        7 | 8 | 23 if electronics && !typing => MenuRoute::ElectronicsEdit,
                        _ if electronics => MenuRoute::Ignore,
                        25 if typing => MenuRoute::SelectText,
                        _ => MenuRoute::Design,
                    };
                    assert_eq!(command.route(electronics, typing), expected, "{command:?}");
                }
            }
        }
    }
}
