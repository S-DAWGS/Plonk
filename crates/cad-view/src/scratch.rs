use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

// A private directory also lets an asynchronous file handoff keep its input
// alive until the desktop session closes.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(parent: &Path) -> std::io::Result<Self> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        loop {
            let id = COUNT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".cascade-export-{}-{id}", std::process::id()));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Run a lock regression while a forked child holds inherited descriptors.
/// The child performs only async-signal-safe calls, never application work or
/// Rust locking after fork. Its wait is bounded; the parent always reaps it,
/// including when a regression assertion in `action` panics.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn with_inherited_fds<T>(action: impl FnOnce() -> T) -> T {
    #[repr(C)]
    struct PollFd { fd: i32, events: i16, revents: i16 }
    unsafe extern "C" {
        fn pipe(fds: *mut i32) -> i32;
        fn fork() -> i32;
        fn poll(fds: *mut PollFd, count: u32, timeout: i32) -> i32;
        fn write(fd: i32, data: *const u8, count: usize) -> isize;
        fn close(fd: i32) -> i32;
        fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
        fn _exit(status: i32) -> !;
    }
    let mut fds = [0; 2];
    assert_eq!(unsafe { pipe(fds.as_mut_ptr()) }, 0);
    let pid = unsafe { fork() };
    if pid == 0 {
        unsafe {
            close(fds[1]);
            let mut ready = PollFd { fd: fds[0], events: 1, revents: 0 }; // POLLIN
            let result = poll(&mut ready, 1, 10_000);
            _exit(if result > 0 { 0 } else { 1 });
        }
    }
    if pid < 0 {
        unsafe { close(fds[0]); close(fds[1]); }
        panic!("fork failed");
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action));
    let mut status = 0;
    unsafe {
        // Keep our read end open until the write so a timed-out child does
        // not produce SIGPIPE. Closing the write end also wakes the child.
        write(fds[1], [1u8].as_ptr(), 1);
        close(fds[0]);
        close(fds[1]);
    }
    let waited = loop {
        let waited = unsafe { waitpid(pid, &mut status, 0) };
        if waited >= 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            break waited;
        }
    };
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
    assert_eq!(waited, pid, "child was not reaped");
    assert_eq!(status, 0, "child did not complete its bounded wait");
    result.unwrap()
}
