//! AppKit menu and file-open actions wake winit and use the workspace's commands.
use std::{
    cell::OnceCell,
    ffi::{c_char, CStr, OsStr},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
};
use winit::event_loop::EventLoopProxy;

thread_local! { static EVENTS: OnceCell<EventLoopProxy<crate::AppEvent>> = const { OnceCell::new() }; }

extern "C" {
    fn cascade_install_menu();
    fn cascade_install_open_documents() -> bool;
    fn cascade_update_menu(state: u32);
    fn cascade_system_reduce_transparency() -> bool;
}

#[no_mangle]
extern "C" fn cascade_menu_action(tag: i32) {
    let Some(command) = crate::menu_commands::MenuCommand::from_tag(tag) else {
        return;
    };
    EVENTS.with(|slot| {
        if let Some(events) = slot.get() {
            let _ = events.send_event(crate::AppEvent::Menu(command));
        }
    });
}

#[no_mangle]
extern "C" fn cascade_open_scene_path(path: *const c_char) -> bool {
    if path.is_null() {
        return false;
    }
    // AppKit supplies a NUL-terminated filesystem representation for this call.
    let path = PathBuf::from(OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes()));
    if !crate::is_finder_scene_path(&path) {
        return false;
    }
    EVENTS.with(|slot| {
        slot.get().is_some_and(|events| events.send_event(crate::AppEvent::FinderOpen(path)).is_ok())
    })
}

pub fn install_open_documents(events: EventLoopProxy<crate::AppEvent>) -> Result<(), &'static str> {
    EVENTS.with(|slot| slot.set(events))
        .map_err(|_| "Couldn't set up Finder opening: the native bridge is already active.")?;
    if unsafe { cascade_install_open_documents() } {
        Ok(())
    } else {
        Err("Finder opening couldn't start. Use File → Open to open a Plonk scene.")
    }
}

pub fn install() {
    // Called by winit on the AppKit main thread once the application has started.
    unsafe { cascade_install_menu() }
}

pub fn update(flags: [bool; 9]) {
    let state = flags
        .into_iter()
        .enumerate()
        .fold(0, |state, (i, flag)| state | (u32::from(flag) << i));
    unsafe { cascade_update_menu(state) }
}

pub fn reduce_transparency() -> bool {
    unsafe { cascade_system_reduce_transparency() }
}
