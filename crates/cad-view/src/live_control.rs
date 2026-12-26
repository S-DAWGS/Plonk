//! Opt-in local control. Geometry changes are applied only on the UI thread.
use cad_model::{Body, Document};
use serde_json::{json, Value};

const MAX_LINE: usize = 64 * 1024;

pub(crate) enum Operation {
    Inspect,
    AddBox(Body),
    Undo,
}

pub(crate) struct Request {
    id: String,
    operation: Operation,
}

impl Request {
    pub(crate) fn edits_document(&self) -> bool {
        !matches!(self.operation, Operation::Inspect)
    }

    pub(crate) fn reject(&self, message: &str) -> Value {
        failure(&self.id, message)
    }
}

fn parse(line: &[u8]) -> Result<Request, String> {
    if line.len() > MAX_LINE {
        return Err("request is too large".into());
    }
    let value: Value = serde_json::from_slice(line).map_err(|_| "invalid JSON")?;
    let object = value.as_object().ok_or("request must be an object")?;
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .ok_or("id must be a string")?;
    if id.is_empty() || id.len() > 128 {
        return Err("id must contain 1 to 128 bytes".into());
    }
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or("op must be a string")?;
    let operation = match op {
        "inspect" | "undo" if object.len() == 2 => {
            if op == "inspect" {
                Operation::Inspect
            } else {
                Operation::Undo
            }
        }
        "add_box" if object.len() == 4 => {
            fn point(value: Option<&Value>) -> Result<[f64; 3], String> {
                let array = value
                    .and_then(Value::as_array)
                    .ok_or("expected a three-number array")?;
                if array.len() != 3 {
                    return Err("expected a three-number array".into());
                }
                let mut point = [0.; 3];
                for (out, item) in point.iter_mut().zip(array) {
                    *out = item
                        .as_f64()
                        .filter(|n| n.is_finite())
                        .ok_or("expected finite numbers")?;
                }
                Ok(point)
            }
            let origin = point(object.get("origin"))?;
            let size = point(object.get("size"))?;
            Operation::AddBox(Body::new(origin, size).map_err(str::to_owned)?)
        }
        _ => return Err("unknown operation or unexpected fields".into()),
    };
    Ok(Request {
        id: id.to_owned(),
        operation,
    })
}

fn failure(id: &str, error: &str) -> Value {
    json!({"id": id, "ok": false, "error": error})
}

/// Returns whether the document changed, so the caller can reset previews and redraw.
pub(crate) fn apply(request: Request, doc: &mut Document) -> (Value, bool) {
    let changed = match request.operation {
        Operation::Inspect => false,
        Operation::AddBox(body) => {
            doc.add(body);
            true
        }
        Operation::Undo => {
            if !doc.undo() {
                return (failure(&request.id, "nothing to undo"), false);
            }
            true
        }
    };
    (
        json!({"id": request.id, "ok": true, "result": {"body_count": doc.bodies().len()}}),
        changed,
    )
}

#[cfg(unix)]
mod socket {
    use super::*;
    use crate::AppEvent;
    use std::{
        fs::{self, File, OpenOptions},
        io::{self, Read, Write},
        os::unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
        path::{Path, PathBuf},
        sync::{
            atomic::{AtomicBool, AtomicU8, Ordering},
            mpsc, Arc,
        },
        time::{Duration, Instant},
    };

    /// Hands one request to the UI thread; false when the UI is gone.
    pub(crate) type Dispatch = Box<dyn Fn(AppEvent) -> bool + Send>;

    const IO_TIMEOUT: Duration = Duration::from_secs(3);
    const UI_TIMEOUT: Duration = Duration::from_secs(5);
    /// macOS keeps 104 bytes for a socket path, including its closing zero.
    const MAX_PATH: usize = 103;

    /// Held by the queued event, including after a client times out.
    pub(crate) struct Permit(Arc<AtomicBool>);

    impl Drop for Permit {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }

    const WAITING: u8 = 0;
    const CLAIMED: u8 = 1;
    const EXPIRED: u8 = 2;

    /// Decides once, for both threads, whether a request runs or times out.
    /// The UI thread must `claim` before applying; the socket thread must
    /// `expire` before reporting a timeout. Only one of the two can succeed,
    /// so a client told "UI timed out" never sees that edit applied later.
    pub(crate) struct Ticket {
        state: Arc<AtomicU8>,
        deadline: Instant,
        /// Set when live control is turned off: waiting requests must not run.
        stop: Arc<AtomicBool>,
    }

    impl Ticket {
        fn new(deadline: Instant, stop: &Arc<AtomicBool>) -> (Self, Self) {
            let state = Arc::new(AtomicU8::new(WAITING));
            let side = |state| Ticket { state, deadline, stop: stop.clone() };
            (side(state.clone()), side(state))
        }

        /// UI side: true means apply the request and send its reply.
        pub(crate) fn claim(&self) -> bool {
            Instant::now() < self.deadline
                && !self.stop.load(Ordering::Acquire)
                && self
                    .state
                    .compare_exchange(WAITING, CLAIMED, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
        }

        /// Socket side: true means the UI never started, so a timeout is the truth.
        fn expire(&self) -> bool {
            self.state
                .compare_exchange(WAITING, EXPIRED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        }
    }

    pub(crate) struct Control {
        path: PathBuf,
        identity: (u64, u64),
        stop: Arc<AtomicBool>,
        /// Held while this Plonk owns the fixed socket path.
        lock: Option<File>,
    }

    impl Drop for Control {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if fs::symlink_metadata(&self.path)
                .is_ok_and(|m| m.file_type().is_socket() && (m.dev(), m.ino()) == self.identity)
            {
                let _ = fs::remove_file(&self.path);
            }
            // Only after the socket is gone may another Plonk take the path.
            if let Some(lock) = &self.lock {
                let _ = lock.unlock();
            }
        }
    }

    fn invalid(message: &'static str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, message)
    }

    fn my_uid() -> u32 {
        // SAFETY: geteuid takes no arguments and has no preconditions.
        unsafe { libc::geteuid() }
    }

    /// The folder must be a real one, owned by this user and closed to others.
    fn check_folder(folder: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(folder)?;
        if !meta.is_dir() || meta.uid() != my_uid() || meta.mode() & 0o7777 != 0o700 {
            return Err(invalid(
                "socket directory must be owned by this user and have mode 0700",
            ));
        }
        Ok(())
    }

    fn validate_path(path: &Path) -> io::Result<()> {
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(invalid("PLONK_SOCKET must be an absolute socket path"));
        }
        let parent = path
            .parent()
            .ok_or_else(|| invalid("missing socket directory"))?;
        check_folder(parent)?;
        match fs::symlink_metadata(path) {
            Ok(_) => Err(invalid("socket path already exists")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Where the switch in Settings listens, always the same for this user.
    /// `tools/plonk-mcp` looks here too when `PLONK_SOCKET` is not set.
    pub(crate) fn fixed_path(root: &Path) -> PathBuf {
        root.join("live").join("plonk.sock")
    }

    /// Listen at the fixed path. A lock file says who owns it, so a socket left
    /// by a crash can be cleared while one in use by another Plonk is not.
    fn start_fixed(root: &Path, dispatch: Dispatch) -> io::Result<Control> {
        let path = fixed_path(root);
        if path.as_os_str().as_bytes().len() > MAX_PATH {
            return Err(invalid("the path to Plonk's data folder is too long for a socket"));
        }
        let folder = root.join("live");
        fs::create_dir_all(root)?;
        match fs::DirBuilder::new().mode(0o700).create(&folder) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        check_folder(&folder)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(folder.join("plonk.lock"))?;
        let busy = || {
            io::Error::new(
                io::ErrorKind::AddrInUse,
                "another Plonk is using it. Turn it off there or close that Plonk, then try again",
            )
        };
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Err(busy()),
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_socket() && meta.uid() == my_uid() => {
                // Someone may have put a listener here by hand with PLONK_SOCKET.
                if UnixStream::connect(&path).is_ok() {
                    return Err(busy());
                }
                fs::remove_file(&path)?;
            }
            Ok(_) => return Err(invalid("something that isn't a socket is in its place")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        start_at(path, Some(lock), dispatch)
    }

    /// Live control for this window: started by `PLONK_SOCKET`, or by the
    /// switch in Settings, which is remembered in `live-control.txt`.
    pub(crate) struct Switch {
        control: Option<Control>,
        root: PathBuf,
        /// `PLONK_SOCKET` was set at launch: it decides, not the switch.
        from_launch: bool,
        problem: Option<String>,
        dispatch: Box<dyn Fn() -> Dispatch>,
    }

    impl Switch {
        /// `use_saved` is false for runs that must not listen on their own.
        pub(crate) fn launch(
            root: PathBuf,
            socket: Option<PathBuf>,
            use_saved: bool,
            dispatch: impl Fn() -> Dispatch + 'static,
        ) -> Self {
            let mut switch = Self {
                control: None,
                from_launch: socket.is_some(),
                problem: None,
                dispatch: Box::new(dispatch),
                root,
            };
            if let Some(path) = socket {
                let started = start_at(path, None, (switch.dispatch)());
                switch.keep(started);
            } else if use_saved
                && fs::read_to_string(switch.file()).is_ok_and(|text| text.trim() == "on")
            {
                let started = start_fixed(&switch.root, (switch.dispatch)());
                switch.keep(started);
            }
            switch
        }

        fn file(&self) -> PathBuf {
            self.root.join("live-control.txt")
        }

        fn keep(&mut self, started: io::Result<Control>) {
            match started {
                Ok(control) => (self.control, self.problem) = (Some(control), None),
                Err(e) => self.problem = Some(format!("Live control couldn't start: {e}.")),
            }
        }

        /// Turn it on or off now, and remember the choice for the next launch.
        pub(crate) fn set(&mut self, on: bool) {
            if self.from_launch {
                // Only for this run: it can be stopped, not started again.
                if !on {
                    self.control = None;
                }
                return;
            }
            self.problem = None;
            if !on {
                self.control = None;
            } else if self.control.is_none() {
                let started = start_fixed(&self.root, (self.dispatch)());
                self.keep(started);
                if self.control.is_none() {
                    return;
                }
            }
            let text = if on { "on\n" } else { "off\n" };
            if let Err(e) =
                fs::create_dir_all(&self.root).and_then(|()| fs::write(self.file(), text))
            {
                self.problem = Some(format!(
                    "Live control is {} for now, but the choice couldn't be saved: {e}.",
                    text.trim()
                ));
            }
        }

        pub(crate) fn on(&self) -> bool {
            self.control.is_some()
        }

        /// The socket in use, or the one the switch would use.
        pub(crate) fn path(&self) -> PathBuf {
            self.control
                .as_ref()
                .map_or_else(|| fixed_path(&self.root), |c| c.path.clone())
        }

        pub(crate) fn from_launch(&self) -> bool {
            self.from_launch
        }

        pub(crate) fn problem(&self) -> Option<&str> {
            self.problem.as_deref()
        }

        /// Stop listening without changing the saved choice, when quitting.
        pub(crate) fn close(&mut self) {
            self.control = None;
        }
    }

    fn start_at(path: PathBuf, lock: Option<File>, dispatch: Dispatch) -> io::Result<Control> {
        validate_path(&path)?;
        let listener = UnixListener::bind(&path)?;
        let meta = fs::symlink_metadata(&path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let control = Control {
            path,
            identity: (meta.dev(), meta.ino()),
            stop: stop.clone(),
            lock,
        };
        fs::set_permissions(&control.path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let pending = Arc::new(AtomicBool::new(false));
        // One worker and one outstanding UI event bound the application queue.
        std::thread::Builder::new()
            .name("plonk-control".into())
            .spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            // macOS hands over the listener's non-blocking mode, which
                            // would refuse a client that takes a moment to write.
                            if stream.set_nonblocking(false).is_ok() {
                                serve(stream, &dispatch, &pending, UI_TIMEOUT, &stop);
                            }
                        }
                        // Nothing waiting, or a passing failure: look again soon.
                        Err(_) => std::thread::sleep(Duration::from_millis(25)),
                    }
                }
            })?;
        Ok(control)
    }

    fn read_line(stream: &mut UnixStream) -> io::Result<Vec<u8>> {
        let deadline = Instant::now() + IO_TIMEOUT;
        let mut line = Vec::new();
        let mut buffer = [0; 1024];
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "request timed out"))?;
            // Round down to whole milliseconds to avoid an invalid timeval on Darwin.
            let millis = (remaining.as_millis() as u64).max(1);
            stream.set_read_timeout(Some(Duration::from_millis(millis)))?;
            let n = stream.read(&mut buffer)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "missing newline",
                ));
            }
            if let Some(pos) = buffer[..n].iter().position(|&b| b == b'\n') {
                if line.len() + pos + 1 > MAX_LINE || pos + 1 != n {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid request length or trailing data",
                    ));
                }
                line.extend_from_slice(&buffer[..pos]);
                return Ok(line);
            }
            if line.len() + n >= MAX_LINE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "request is too large",
                ));
            }
            line.extend_from_slice(&buffer[..n]);
        }
    }

    #[test]
    fn exchange_real_lines_with_document() {
        let mut doc = Document::default();
        let pending = Arc::new(AtomicBool::new(false));
        for (line, count) in [
            (r#"{"id":"a","op":"inspect"}"#, Some(0)),
            (
                r#"{"id":"a","op":"add_box","origin":[0,0,0],"size":[0,2,3]}"#,
                None,
            ),
            (
                r#"{"id":"a","op":"add_box","origin":[0,0,0],"size":[1,2,3]}"#,
                Some(1),
            ),
            (r#"{"id":"a","op":"inspect"}"#, Some(1)),
            (r#"{"id":"a","op":"undo"}"#, Some(0)),
            (r#"{"id":"a","op":"inspect"}"#, Some(0)),
        ] {
            let (mut client, server) = UnixStream::pair().unwrap();
            writeln!(client, "{line}").unwrap();
            serve(
                server,
                |event| {
                    let AppEvent::Control(request, sender, ticket, _permit) = event else {
                        panic!()
                    };
                    assert!(ticket.claim());
                    sender.send(apply(request, &mut doc).0).unwrap();
                    true
                },
                &pending,
                UI_TIMEOUT,
                &Arc::default(),
            );
            let mut response = String::new();
            client.read_to_string(&mut response).unwrap();
            assert!(response.ends_with('\n'));
            let result: Value = serde_json::from_str(&response).unwrap();
            assert_eq!(result["id"], "a");
            assert_eq!(result["ok"], count.is_some());
            if let Some(n) = count {
                assert_eq!(result["result"]["body_count"], n);
            }
        }
    }

    /// Sends one add_box through `serve` with a 50 ms limit. The fake UI thread
    /// waits `ui_delay` before claiming and `apply_delay` before replying.
    /// Returns the client's reply and the body count afterwards.
    #[cfg(test)]
    fn race(ui_delay: u64, apply_delay: u64) -> (Value, usize) {
        let doc = Arc::new(std::sync::Mutex::new(Document::default()));
        let pending = Arc::new(AtomicBool::new(false));
        let (mut client, server) = UnixStream::pair().unwrap();
        writeln!(
            client,
            r#"{{"id":"r","op":"add_box","origin":[0,0,0],"size":[1,2,3]}}"#
        )
        .unwrap();
        let ui_doc = doc.clone();
        let mut ui = None;
        serve(
            server,
            |event| {
                let AppEvent::Control(request, sender, ticket, permit) = event else {
                    panic!()
                };
                ui = Some(std::thread::spawn(move || {
                    let _permit = permit;
                    std::thread::sleep(Duration::from_millis(ui_delay));
                    if ticket.claim() {
                        std::thread::sleep(Duration::from_millis(apply_delay));
                        let reply = apply(request, &mut ui_doc.lock().unwrap()).0;
                        let _ = sender.try_send(reply);
                    }
                }));
                true
            },
            &pending,
            Duration::from_millis(50),
            &Arc::default(),
        );
        ui.unwrap().join().unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        let count = doc.lock().unwrap().bodies().len();
        (serde_json::from_str(&response).unwrap(), count)
    }

    #[test]
    fn edit_started_before_the_limit_reports_its_real_result() {
        // Claimed at ~0 ms, finished at ~150 ms: past the 50 ms limit.
        let (reply, count) = race(0, 150);
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(count, 1);
    }

    #[test]
    fn edit_reported_as_timed_out_is_never_applied() {
        // The UI only gets to it at ~150 ms, after the client was told it timed out.
        let (reply, count) = race(150, 0);
        assert_eq!(reply["error"], "UI timed out", "{reply}");
        assert_eq!(count, 0);
    }

    #[test]
    fn ticket_claim_and_expire_exclude_each_other() {
        let later = Instant::now() + Duration::from_secs(60);
        let stop = Arc::default();
        let (ui, socket) = Ticket::new(later, &stop);
        assert!(ui.claim());
        assert!(!socket.expire());
        let (ui, socket) = Ticket::new(later, &stop);
        assert!(socket.expire());
        assert!(!ui.claim());
        let (ui, _socket) = Ticket::new(Instant::now(), &stop);
        assert!(!ui.claim(), "past the deadline");
        let (ui, _socket) = Ticket::new(later, &stop);
        stop.store(true, Ordering::Release);
        assert!(!ui.claim(), "turned off while waiting");
    }

    /// A short private data folder, and a Plonk whose UI thread is a real thread.
    #[cfg(test)]
    struct Bench {
        root: PathBuf,
        doc: Arc<std::sync::Mutex<Document>>,
    }

    #[cfg(test)]
    impl Bench {
        fn new(name: &str) -> Self {
            // Socket paths are short, so keep this out of the long temp folder.
            let root = PathBuf::from(format!("/tmp/plonk-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            Self { root, doc: Arc::default() }
        }

        fn launch(&self, socket: Option<PathBuf>) -> Switch {
            let doc = self.doc.clone();
            Switch::launch(self.root.clone(), socket, true, move || {
                let doc = doc.clone();
                Box::new(move |event| {
                    let AppEvent::Control(request, reply, ticket, permit) = event else {
                        panic!()
                    };
                    let doc = doc.clone();
                    std::thread::spawn(move || {
                        let _permit = permit;
                        if ticket.claim() {
                            let _ = reply.try_send(apply(request, &mut doc.lock().unwrap()).0);
                        }
                    });
                    true
                })
            })
        }

        fn saved(&self) -> String {
            fs::read_to_string(self.root.join("live-control.txt")).unwrap_or_default()
        }
    }

    #[cfg(test)]
    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// One request, sent `pause` after connecting. None when nobody listens.
    #[cfg(test)]
    fn ask(path: &Path, op: &str, pause: Duration) -> Option<Value> {
        let mut client = UnixStream::connect(path).ok()?;
        std::thread::sleep(pause);
        writeln!(client, r#"{{"id":"t",{op}}}"#).unwrap();
        let mut text = String::new();
        client.read_to_string(&mut text).unwrap();
        Some(serde_json::from_str(&text).unwrap())
    }

    #[cfg(test)]
    const NOW: Duration = Duration::ZERO;
    #[cfg(test)]
    const INSPECT: &str = r#""op":"inspect""#;

    #[test]
    fn switch_is_off_until_turned_on_and_is_remembered() {
        let bench = Bench::new("remember");
        let path = fixed_path(&bench.root);
        let mut plonk = bench.launch(None);
        assert!(!plonk.on() && plonk.problem().is_none());
        assert!(!bench.root.exists(), "off leaves nothing behind");
        plonk.set(true);
        assert!(plonk.on(), "{:?}", plonk.problem());
        assert_eq!(plonk.path(), path);
        assert_eq!(fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o7777, 0o700);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let add = r#""op":"add_box","origin":[0,0,0],"size":[1,2,3]"#;
        assert_eq!(ask(&path, add, NOW).unwrap()["result"]["body_count"], 1);
        // Quitting removes the socket and keeps the choice.
        plonk.close();
        assert!(!path.exists());
        assert_eq!(bench.saved(), "on\n");
        let mut plonk = bench.launch(None);
        assert_eq!(ask(&path, INSPECT, NOW).unwrap()["result"]["body_count"], 1);
        plonk.set(false);
        assert!(!plonk.on() && !path.exists());
        assert!(ask(&path, INSPECT, NOW).is_none());
        assert!(!bench.launch(None).on());
    }

    #[test]
    fn a_client_may_pause_before_it_writes() {
        let bench = Bench::new("pause");
        let mut plonk = bench.launch(None);
        plonk.set(true);
        let reply = ask(&plonk.path(), INSPECT, Duration::from_millis(300)).unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
    }

    #[test]
    fn a_socket_left_by_a_crash_is_cleared() {
        let bench = Bench::new("crash");
        let path = fixed_path(&bench.root);
        fs::create_dir_all(&bench.root).unwrap();
        fs::DirBuilder::new().mode(0o700).create(path.parent().unwrap()).unwrap();
        // Dropping a listener leaves its file, the way a crash does.
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        let mut plonk = bench.launch(None);
        plonk.set(true);
        assert!(plonk.on(), "{:?}", plonk.problem());
        assert_eq!(ask(&path, INSPECT, NOW).unwrap()["ok"], true);
    }

    #[test]
    fn a_second_plonk_waits_its_turn() {
        let bench = Bench::new("second");
        let path = fixed_path(&bench.root);
        let mut first = bench.launch(None);
        first.set(true);
        let mut second = bench.launch(None);
        assert!(!second.on());
        assert!(second.problem().unwrap().contains("another Plonk"), "{:?}", second.problem());
        second.set(true);
        assert!(!second.on());
        assert_eq!(ask(&path, INSPECT, NOW).unwrap()["ok"], true, "the first still answers");
        drop(second);
        assert!(path.exists(), "closing the second leaves the first alone");
        let mut second = bench.launch(None);
        first.close();
        second.set(true);
        assert!(second.on() && second.problem().is_none());
        assert_eq!(ask(&path, INSPECT, NOW).unwrap()["ok"], true);
    }

    #[test]
    fn a_listener_without_the_lock_is_not_replaced() {
        let bench = Bench::new("by-hand");
        let path = fixed_path(&bench.root);
        fs::create_dir_all(&bench.root).unwrap();
        fs::DirBuilder::new().mode(0o700).create(path.parent().unwrap()).unwrap();
        let by_hand = bench.launch(Some(path.clone()));
        assert!(by_hand.on() && by_hand.from_launch());
        let mut plonk = bench.launch(None);
        plonk.set(true);
        assert!(!plonk.on());
        assert_eq!(ask(&path, INSPECT, NOW).unwrap()["ok"], true);
    }

    #[test]
    fn unsafe_places_are_refused() {
        let bench = Bench::new("unsafe");
        let path = fixed_path(&bench.root);
        let folder = path.parent().unwrap();
        fs::create_dir_all(folder).unwrap();
        fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
        let mut plonk = bench.launch(None);
        plonk.set(true);
        assert!(!plonk.on() && plonk.problem().unwrap().contains("0700"));
        assert_eq!(bench.saved(), "", "a failed start is not remembered");
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&path, "keep me").unwrap();
        plonk.set(true);
        assert!(!plonk.on());
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep me");
        let long = bench.root.join("a".repeat(90));
        assert!(start_fixed(&long, Box::new(|_| true)).is_err());
        assert!(!long.exists());
    }

    #[test]
    fn plonk_socket_decides_when_it_is_set() {
        let bench = Bench::new("env");
        fs::create_dir_all(&bench.root).unwrap();
        fs::write(bench.root.join("live-control.txt"), "on\n").unwrap();
        let folder = bench.root.join("mine");
        fs::DirBuilder::new().mode(0o700).create(&folder).unwrap();
        let path = folder.join("p.sock");
        let mut plonk = bench.launch(Some(path.clone()));
        assert!(plonk.on() && plonk.from_launch());
        assert_eq!(plonk.path(), path);
        assert!(!fixed_path(&bench.root).exists());
        assert_eq!(ask(&path, INSPECT, NOW).unwrap()["ok"], true);
        plonk.set(false);
        assert!(!plonk.on() && !path.exists());
        assert_eq!(bench.saved(), "on\n", "the saved switch is not touched");
        // A bad path is reported; the switch's path is not used instead.
        let plonk = bench.launch(Some("relative.sock".into()));
        assert!(!plonk.on() && plonk.problem().is_some());
    }

    fn serve(
        mut stream: UnixStream,
        dispatch: impl FnOnce(AppEvent) -> bool,
        pending: &Arc<AtomicBool>,
        ui_timeout: Duration,
        stop: &Arc<AtomicBool>,
    ) {
        let reply = match read_line(&mut stream) {
            Ok(line) => {
                // Preserve a bounded string id in errors for otherwise invalid requests.
                let id = serde_json::from_slice::<Value>(&line)
                    .ok()
                    .and_then(|v| {
                        v.get("id")
                            .and_then(Value::as_str)
                            .filter(|s| s.len() <= 128)
                            .map(str::to_owned)
                    })
                    .unwrap_or_default();
                match parse(&line) {
                    Ok(request) => {
                        if pending
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_err()
                        {
                            let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                            let mut bytes =
                                serde_json::to_vec(&failure(&id, "UI is busy")).unwrap_or_default();
                            bytes.push(b'\n');
                            let _ = stream.write_all(&bytes);
                            return;
                        }
                        let permit = Permit(pending.clone());
                        let (sender, receiver) = mpsc::sync_channel(1);
                        let (ui_ticket, ticket) = Ticket::new(Instant::now() + ui_timeout, stop);
                        if !dispatch(AppEvent::Control(request, sender, ui_ticket, permit)) {
                            failure(&id, "UI is unavailable")
                        } else {
                            match receiver.recv_timeout(ui_timeout) {
                                Ok(reply) => reply,
                                Err(mpsc::RecvTimeoutError::Disconnected) => {
                                    failure(&id, "UI is unavailable")
                                }
                                // Too late for the UI to start: report the timeout.
                                Err(mpsc::RecvTimeoutError::Timeout) if ticket.expire() => {
                                    failure(&id, "UI timed out")
                                }
                                // The UI already started this request: wait for its real result.
                                Err(mpsc::RecvTimeoutError::Timeout) => receiver
                                    .recv()
                                    .unwrap_or_else(|_| failure(&id, "UI is unavailable")),
                            }
                        }
                    }
                    Err(error) => failure(&id, &error),
                }
            }
            Err(_) => failure("", "invalid or incomplete request"),
        };
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        if let Ok(mut bytes) = serde_json::to_vec(&reply) {
            bytes.push(b'\n');
            let _ = stream.write_all(&bytes);
        }
    }
}

/// The sign shown over every workspace while tools can connect. Returns true
/// when its Turn off button is pressed.
pub(crate) fn sign(ctx: &egui::Context, at: egui::Pos2) -> bool {
    egui::Area::new(egui::Id::new("live-control-sign"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(at)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(egui::Color32::from_rgb(255, 170, 60), "●");
                        ui.strong("Live control on").on_hover_text(
                            "Programs on this Mac can read this document, add boxes and undo.",
                        );
                        ui.small_button("Turn off").clicked()
                    })
                    .inner
                })
                .inner
        })
        .inner
}

#[cfg(unix)]
pub(crate) use socket::{Permit, Switch, Ticket};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_supported_requests() {
        assert!(parse(br#"{"id":"1","op":"inspect"}"#).is_ok());
        assert!(parse(br#"{"id":"3","op":"undo"}"#).is_ok());
        for line in [
            r#"{"id":"1","op":"inspect","extra":1}"#,
            r#"{"id":1,"op":"inspect"}"#,
            r#"{"id":"1","op":"eval"}"#,
            r#"{"id":"2","op":"add_box","origin":[0,0],"size":[1,2,3]}"#,
            r#"{"id":"2","op":"add_box","origin":[0,0,0],"size":[1,0,3]}"#,
            r#"{"id":"2","op":"add_box","origin":[0,0,0],"size":[1,-2,3]}"#,
            r#"{"id":"2","op":"add_box","origin":[0,0,0],"size":[1,1e400,3]}"#,
            r#"{"id":"2","op":"add_box","origin":[1e300,0,0],"size":[1,2,3]}"#,
        ] {
            assert!(parse(line.as_bytes()).is_err(), "{line}");
        }
        assert!(parse(&vec![b' '; MAX_LINE + 1]).is_err());
    }

    #[test]
    fn edits_and_undo_use_document_history() {
        let mut doc = Document::default();
        let (reply, changed) = apply(
            parse(br#"{"id":"2","op":"add_box","origin":[0,0,0],"size":[10,20,30]}"#).unwrap(),
            &mut doc,
        );
        assert!(changed);
        assert_eq!(reply, json!({"id":"2","ok":true,"result":{"body_count":1}}));
        let (reply, changed) = apply(parse(br#"{"id":"1","op":"inspect"}"#).unwrap(), &mut doc);
        assert!(!changed);
        assert_eq!(reply["result"]["body_count"], 1);
        let (reply, changed) = apply(parse(br#"{"id":"3","op":"undo"}"#).unwrap(), &mut doc);
        assert!(changed);
        assert_eq!(reply["result"]["body_count"], 0);
        let (reply, changed) = apply(parse(br#"{"id":"4","op":"undo"}"#).unwrap(), &mut doc);
        assert!(!changed);
        assert_eq!(reply["ok"], false);
    }
}
