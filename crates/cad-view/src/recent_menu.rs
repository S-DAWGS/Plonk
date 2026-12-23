//! Native File → Open Recent on macOS, plus the DXF and SVG items, added to the File menu
//! that `mac_menu.m` builds. Uses AppKit through the Objective-C runtime.
use std::{
    cell::OnceCell,
    ffi::{c_char, c_void, CStr, CString},
    path::PathBuf,
};
use winit::event_loop::EventLoopProxy;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileCommand {
    ExportDxf,
    ExportSketchSvg,
    ExportDrillTemplate,
    ExportSketchOutlineSvg,
    ImportDxf,
    ImportCsv,
    ImportSvg,
    ImportKicad,
    ExportKicad,
    Recent(usize),
    ClearRecent,
    /// An autosave from File → Open Autosave, by its place in the list.
    Autosave(usize),
    NewFromTemplate,
}

type Object = *mut c_void;
type Sel = *mut c_void;

#[link(name = "AppKit", kind = "framework")]
extern "C" {}

#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> Object;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_allocateClassPair(parent: Object, name: *const c_char, extra: usize) -> Object;
    fn objc_registerClassPair(class: Object);
    fn class_addMethod(
        class: Object,
        name: Sel,
        implementation: *const c_void,
        types: *const c_char,
    ) -> bool;
    fn objc_msgSend();
}

macro_rules! send {
    ($receiver:expr, $selector:expr => $result:ty $(, $value:expr => $argument:ty)* $(,)?) => {{
        let method: extern "C" fn(Object, Sel, $($argument),*) -> $result =
            std::mem::transmute(objc_msgSend as *const ());
        method($receiver, sel_registerName($selector.as_ptr()) $(, $value)*)
    }};
}

thread_local! { static EVENTS: OnceCell<EventLoopProxy<crate::AppEvent>> = const { OnceCell::new() }; }

extern "C" fn select(_: Object, _: Sel, item: Object) {
    // The selector is registered only for our NSMenuItems, and delivered by AppKit.
    let tag = unsafe { send!(item, c"tag" => isize) };
    let action = match tag {
        6 => FileCommand::ExportDxf,
        8 => FileCommand::ClearRecent,
        9 => FileCommand::ImportDxf,
        14 => FileCommand::ImportSvg,
        10 => FileCommand::ImportKicad,
        11 => FileCommand::ExportKicad,
        12 => FileCommand::ExportDrillTemplate,
        13 => FileCommand::ImportCsv,
        15 => FileCommand::ExportSketchSvg,
        16 => FileCommand::ExportSketchOutlineSvg,
        17 => FileCommand::NewFromTemplate,
        100..=109 => FileCommand::Recent(tag as usize - 100),
        200..=299 => FileCommand::Autosave(tag as usize - 200),
        _ => return,
    };
    EVENTS.with(|slot| {
        if let Some(events) = slot.get() {
            let _ = events.send_event(crate::AppEvent::File(action));
        }
    });
}

unsafe fn string(s: &str) -> Object {
    let text = CString::new(s.replace('\0', "�")).expect("NUL was replaced");
    send!(objc_getClass(c"NSString".as_ptr()), c"stringWithUTF8String:" => Object, text.as_ptr() => *const c_char)
}

unsafe fn menu(title: &str) -> Object {
    let object = send!(objc_getClass(c"NSMenu".as_ptr()), c"alloc" => Object);
    send!(object, c"initWithTitle:" => Object, string(title) => Object)
}

unsafe fn item(title: &str, action: Option<&CStr>, key: &str) -> Object {
    let object = send!(objc_getClass(c"NSMenuItem".as_ptr()), c"alloc" => Object);
    let action = action.map_or(std::ptr::null_mut(), |action| {
        sel_registerName(action.as_ptr())
    });
    send!(object, c"initWithTitle:action:keyEquivalent:" => Object,
        string(title) => Object, action => Sel, string(key) => Object)
}

unsafe fn separator(menu: Object) {
    let item = send!(objc_getClass(c"NSMenuItem".as_ptr()), c"separatorItem" => Object);
    send!(menu, c"addItem:" => (), item => Object);
}

unsafe fn add(menu: Object, title: &str, key: &str, tag: isize, target: Object) -> Object {
    let item = item(title, Some(c"cascadeChoose:"), key);
    send!(item, c"setTarget:" => (), target => Object);
    send!(item, c"setTag:" => (), tag => isize);
    send!(menu, c"addItem:" => (), item => Object);
    send!(item, c"release" => ());
    item
}

pub struct RecentMenu {
    submenu: Object,
    /// File → Open Autosave: autosaves kept apart from the files you opened.
    autosaves: Object,
    drill_template: Object,
    target: Object,
    shown: Vec<(PathBuf, bool)>,
    shown_autosaves: Option<Vec<String>>,
}

impl RecentMenu {
    pub fn install(events: EventLoopProxy<crate::AppEvent>) -> Option<Self> {
        EVENTS.with(|slot| slot.set(events)).ok()?;
        // Runs on the application main thread, after `mac_menu` has built the bar.
        unsafe {
            let parent = objc_getClass(c"NSObject".as_ptr());
            let class = objc_allocateClassPair(parent, c"CascadeRecentMenuTarget".as_ptr(), 0);
            if class.is_null() {
                return None;
            }
            class_addMethod(
                class,
                sel_registerName(c"cascadeChoose:".as_ptr()),
                select as *const c_void,
                c"v@:@".as_ptr(),
            );
            objc_registerClassPair(class);
            let target = send!(class, c"new" => Object);
            let app =
                send!(objc_getClass(c"NSApplication".as_ptr()), c"sharedApplication" => Object);
            let bar = send!(app, c"mainMenu" => Object);
            if bar.is_null() {
                return None;
            }

            let file_title = send!(bar, c"itemWithTitle:" => Object, string("File") => Object);
            if file_title.is_null() {
                return None;
            }
            let file = send!(file_title, c"submenu" => Object);

            let template = item("New from Template…", Some(c"cascadeChoose:"), "");
            send!(template, c"setTarget:" => (), target => Object);
            send!(template, c"setTag:" => (), 17_isize => isize);
            send!(file, c"insertItem:atIndex:" => (), template => Object, 0_isize => isize);
            send!(template, c"release" => ());

            // Open Recent, right under Open….
            let submenu = menu("Open Recent");
            let entry = item("Open Recent", None, "");
            send!(entry, c"setSubmenu:" => (), submenu => Object);
            send!(file, c"insertItem:atIndex:" => (), entry => Object, 1_isize => isize);
            send!(entry, c"release" => ());

            // Open Autosave, right under Open Recent.
            let autosaves = menu("Open Autosave");
            let entry = item("Open Autosave", None, "");
            send!(entry, c"setSubmenu:" => (), autosaves => Object);
            send!(file, c"insertItem:atIndex:" => (), entry => Object, 2_isize => isize);
            send!(entry, c"release" => ());
            send!(autosaves, c"setAutoenablesItems:" => (), false => bool);

            // DXF, CSV, SVG and KiCad join File → Import (built in `mac_menu.m`).
            let import = send!(file, c"itemWithTitle:" => Object, string("Import") => Object);
            if !import.is_null() {
                let import = send!(import, c"submenu" => Object);
                add(import, "DXF as Sketch…", "", 9, target);
                add(import, "XY CSV as Sketch…", "", 13, target);
                add(import, "SVG as Sketch…", "", 14, target);
                add(import, "KiCad Board…", "", 10, target);
            }

            // Add the face and board exports.
            let export = send!(file, c"itemWithTitle:" => Object, string("Export") => Object);
            let mut drill_template = std::ptr::null_mut();
            if !export.is_null() {
                add(
                    send!(export, c"submenu" => Object),
                    "Face as DXF…",
                    "",
                    6,
                    target,
                );
                add(
                    send!(export, c"submenu" => Object),
                    "Sketch as SVG…",
                    "",
                    15,
                    target,
                );
                drill_template = add(
                    send!(export, c"submenu" => Object),
                    "Drill template (SVG)…",
                    "",
                    12,
                    target,
                );
                send!(drill_template, c"setHidden:" => (), true => bool);
                add(send!(export, c"submenu" => Object), "Sketch outline as SVG…", "", 16, target);
                add(
                    send!(export, c"submenu" => Object),
                    "KiCad Board…",
                    "",
                    11,
                    target,
                );
            }

            send!(submenu, c"setAutoenablesItems:" => (), false => bool);
            let mut menu = Self {
                submenu,
                autosaves,
                drill_template,
                target,
                shown: Vec::new(),
                shown_autosaves: None,
            };
            menu.rebuild(&[]);
            menu.update_autosaves(&[]);
            Some(menu)
        }
    }

    pub fn show_drill_template(&self, show: bool) {
        if !self.drill_template.is_null() {
            unsafe { send!(self.drill_template, c"setHidden:" => (), !show => bool) }
        }
    }

    pub fn update(&mut self, paths: &[PathBuf]) {
        let next: Vec<_> = paths
            .iter()
            .map(|path| (path.clone(), path.is_file()))
            .collect();
        if next != self.shown {
            self.rebuild(&next);
            self.shown = next;
        }
    }

    fn rebuild(&mut self, paths: &[(PathBuf, bool)]) {
        unsafe {
            send!(self.submenu, c"removeAllItems" => ());
            for (index, (path, exists)) in paths.iter().enumerate() {
                let title = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                let duplicate = paths
                    .iter()
                    .filter(|(other, _)| other.file_name() == path.file_name())
                    .count()
                    > 1;
                let label = if duplicate {
                    path.display().to_string()
                } else {
                    title.into_owned()
                };
                let item = add(self.submenu, &label, "", index as isize + 100, self.target);
                send!(item, c"setEnabled:" => (), *exists => bool);
            }
            if !paths.is_empty() {
                separator(self.submenu);
            }
            let clear = add(self.submenu, "Clear Menu", "", 8, self.target);
            send!(clear, c"setEnabled:" => (), !paths.is_empty() => bool);
        }
    }

    /// Fill File → Open Autosave with these labels, newest first.
    pub fn update_autosaves(&mut self, labels: &[String]) {
        if self.shown_autosaves.as_deref() == Some(labels) {
            return;
        }
        unsafe {
            send!(self.autosaves, c"removeAllItems" => ());
            if labels.is_empty() {
                let none = add(self.autosaves, "No autosaves", "", 0, self.target);
                send!(none, c"setEnabled:" => (), false => bool);
            }
            for (index, label) in labels.iter().take(100).enumerate() {
                add(self.autosaves, label, "", 200 + index as isize, self.target);
            }
        }
        self.shown_autosaves = Some(labels.to_vec());
    }

    pub fn has_paths(&self, paths: &[PathBuf]) -> bool {
        self.shown
            .iter()
            .map(|(path, _)| path.as_path())
            .eq(paths.iter().map(PathBuf::as_path))
    }
}

impl Drop for RecentMenu {
    fn drop(&mut self) {
        // AppKit retains the submenu through the File item; release our own reference.
        unsafe {
            send!(self.submenu, c"release" => ());
            send!(self.autosaves, c"release" => ());
            send!(self.target, c"release" => ());
        }
    }
}
