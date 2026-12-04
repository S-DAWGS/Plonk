//! AppKit menu actions wake winit and use the same commands as the workspace.
use std::cell::OnceCell;
use winit::event_loop::EventLoopProxy;

thread_local! { static EVENTS: OnceCell<EventLoopProxy<crate::AppEvent>> = const { OnceCell::new() }; }

extern "C" {
    fn cascade_install_menu();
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

pub fn install(events: EventLoopProxy<crate::AppEvent>) {
    if EVENTS.with(|slot| slot.set(events)).is_ok() {
        // Called by winit on the AppKit main thread once the application has started.
        unsafe { cascade_install_menu() }
    }
}

pub fn update(flags: [bool; 7]) {
    let state = flags
        .into_iter()
        .enumerate()
        .fold(0, |state, (i, flag)| state | (u32::from(flag) << i));
    unsafe { cascade_update_menu(state) }
}

pub fn reduce_transparency() -> bool {
    unsafe { cascade_system_reduce_transparency() }
}
