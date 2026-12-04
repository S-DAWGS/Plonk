//! Bounded local JSONL diagnostics. Only typed outcomes, counts and timings may
//! reach disk; paths, model contents and arbitrary error text are not accepted.
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{self, Receiver, SyncSender, TrySendError},
        Arc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const QUEUE: usize = 256;
const FILE_BYTES: usize = 512 * 1024;
const KEEP_FILES: usize = 8;

#[derive(Clone, Copy)]
pub(crate) enum Operation {
    SceneOpen,
    StepImport,
    PeakMemory,
    SceneSave,
    VersionWrite,
    Autosave,
    Frame,
    Surface,
    CuraSlice,
    CuraPreview,
    Recovery,
    ElectronicsSync,
    SchematicSave,
    Diagnostics,
}

impl Operation {
    fn label(self) -> &'static str {
        match self {
            Self::SceneOpen => "scene_open",
            Self::StepImport => "step_import",
            Self::PeakMemory => "peak_memory",
            Self::SceneSave => "scene_save",
            Self::VersionWrite => "version_write",
            Self::Autosave => "autosave",
            Self::Frame => "frame",
            Self::Surface => "surface",
            Self::CuraSlice => "cura_slice",
            Self::CuraPreview => "cura_preview",
            Self::Recovery => "recovery",
            Self::ElectronicsSync => "electronics_sync",
            Self::SchematicSave => "schematic_save",
            Self::Diagnostics => "diagnostics",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Outcome {
    Ok,
    Error,
    Cancelled,
    Timeout,
    Lost,
    Outdated,
    OutOfMemory,
    Conflict,
    Dropped,
}

impl Outcome {
    fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
            Self::Timeout => "timeout",
            Self::Lost => "lost",
            Self::Outdated => "outdated",
            Self::OutOfMemory => "out_of_memory",
            Self::Conflict => "conflict",
            Self::Dropped => "dropped",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Event {
    operation: Operation,
    outcome: Outcome,
    elapsed_us: Option<u64>,
    operation_id: Option<u64>,
    bytes: Option<u64>,
    bodies: Option<u64>,
    triangles: Option<u64>,
    count: Option<u64>,
}

impl Event {
    pub(crate) fn new(operation: Operation, outcome: Outcome) -> Self {
        Self {
            operation,
            outcome,
            elapsed_us: None,
            operation_id: None,
            bytes: None,
            bodies: None,
            triangles: None,
            count: None,
        }
    }

    pub(crate) fn elapsed(mut self, duration: Duration) -> Self {
        self.elapsed_us = Some(duration.as_micros().try_into().unwrap_or(u64::MAX));
        self
    }

    pub(crate) fn operation_id(mut self, value: u64) -> Self {
        self.operation_id = Some(value);
        self
    }

    pub(crate) fn bytes(mut self, value: u64) -> Self {
        self.bytes = Some(value);
        self
    }

    pub(crate) fn bodies(mut self, value: u64) -> Self {
        self.bodies = Some(value);
        self
    }

    pub(crate) fn triangles(mut self, value: u64) -> Self {
        self.triangles = Some(value);
        self
    }

    pub(crate) fn count(mut self, value: u64) -> Self {
        self.count = Some(value);
        self
    }

    fn json(self, time_ms: u128) -> String {
        use std::fmt::Write as _;
        let mut line = format!(
            "{{\"schema\":1,\"time_ms\":{time_ms},\"operation\":\"{}\",\"outcome\":\"{}\"",
            self.operation.label(),
            self.outcome.label(),
        );
        for (name, value) in [
            ("elapsed_us", self.elapsed_us),
            ("operation_id", self.operation_id),
            ("bytes", self.bytes),
            ("bodies", self.bodies),
            ("triangles", self.triangles),
            ("count", self.count),
        ] {
            if let Some(value) = value {
                let _ = write!(line, ",\"{name}\":{value}");
            }
        }
        line.push_str("}\n");
        line
    }
}

enum Message {
    Event { event: Event, time_ms: u128 },
    Flush(SyncSender<()>),
}

struct Sink {
    sender: SyncSender<Message>,
    dropped: Arc<AtomicU64>,
    next_id: AtomicU64,
}

/// Clones share one bounded queue. Dropping the final handle closes the queue;
/// the writer drains in the background. An immediate process exit may lose its tail.
#[derive(Clone, Default)]
pub(crate) struct Diagnostics(Option<Arc<Sink>>);

impl Diagnostics {
    pub(crate) fn new(log_dir: PathBuf) -> Self {
        let (sender, receiver) = mpsc::sync_channel(QUEUE);
        let dropped = Arc::new(AtomicU64::new(0));
        let missed = dropped.clone();
        let started = thread::Builder::new()
            .name("plonk-diagnostics".into())
            .spawn(move || {
                let _ = write_events(log_dir, receiver, &missed);
            });
        Self(started.ok().map(|_| {
            Arc::new(Sink {
                sender,
                dropped,
                next_id: AtomicU64::new(1),
            })
        }))
    }

    pub(crate) fn next_operation_id(&self) -> u64 {
        self.0
            .as_ref()
            .map_or(0, |sink| sink.next_id.fetch_add(1, Relaxed))
    }

    pub(crate) fn record(&self, event: Event) {
        if let Some(sink) = &self.0 {
            let message = Message::Event {
                event,
                time_ms: now().as_millis(),
            };
            if matches!(sink.sender.try_send(message), Err(TrySendError::Full(_))) {
                sink.dropped.fetch_add(1, Relaxed);
            }
        }
    }

    /// Best-effort acknowledgement of previously queued writes on normal exit.
    /// Does not force data to disk or extend the wait beyond the caller's budget.
    pub(crate) fn flush_for(&self, wait: Duration) -> bool {
        let Some(sink) = &self.0 else { return true };
        let started = Instant::now();
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut request = Message::Flush(sender);
        loop {
            match sink.sender.try_send(request) {
                Ok(()) => {
                    return receiver
                        .recv_timeout(wait.saturating_sub(started.elapsed()))
                        .is_ok()
                }
                Err(TrySendError::Disconnected(_)) => return false,
                Err(TrySendError::Full(pending)) => request = pending,
            }
            let remaining = wait.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return false;
            }
            thread::sleep(remaining.min(Duration::from_millis(1)));
        }
    }
}

fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

fn write_events(
    log_dir: PathBuf,
    receiver: Receiver<Message>,
    dropped: &AtomicU64,
) -> io::Result<()> {
    let mut writer = RotatingLog::new(log_dir, FILE_BYTES, KEEP_FILES);
    let mut retry_at = None;
    let mut warned = false;
    for message in receiver {
        if retry_at.is_some_and(|retry_at| Instant::now() < retry_at) {
            if matches!(message, Message::Event { .. }) {
                dropped.fetch_add(1, Relaxed);
            }
            continue;
        }
        let pending_event = matches!(message, Message::Event { .. });
        let result = record_drops(&mut writer, dropped).and_then(|()| {
            match message {
                Message::Event { event, time_ms } => {
                    if matches!(event.operation, Operation::PeakMemory) {
                        if let Some(bytes) = peak_resident_bytes() {
                            writer.line(&event.bytes(bytes).json(time_ms))?;
                        }
                    } else {
                        writer.line(&event.json(time_ms))?;
                    }
                }
                Message::Flush(ack) => {
                    if let Some(file) = &mut writer.file {
                        file.flush()?;
                    }
                    let _ = ack.try_send(());
                }
            }
            Ok(())
        });
        if result.is_err() {
            if pending_event {
                dropped.fetch_add(1, Relaxed);
            }
            // A failed write may have left a partial line. Resume in a new
            // file instead of appending to it. All retry work stays off the UI.
            writer.file = None;
            retry_at = Some(Instant::now() + Duration::from_millis(250));
            if !warned {
                eprintln!("Couldn't write Plonk diagnostics. Will retry.");
                warned = true;
            }
        } else {
            retry_at = None;
        }
    }
    record_drops(&mut writer, dropped)
}

fn peak_resident_bytes() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn plonk_peak_resident_bytes() -> u64;
        }
        // The native routine reads this process's resource usage and returns
        // zero on error. It takes no pointers or external input.
        let bytes = unsafe { plonk_peak_resident_bytes() };
        (bytes > 0).then_some(bytes)
    }
    #[cfg(not(target_os = "macos"))]
    None
}

fn record_drops(writer: &mut RotatingLog, dropped: &AtomicU64) -> io::Result<()> {
    let count = dropped.swap(0, Relaxed);
    if count > 0 {
        if let Err(error) = writer.line(
            &Event::new(Operation::Diagnostics, Outcome::Dropped)
                .count(count)
                .json(now().as_millis()),
        ) {
            dropped.fetch_add(count, Relaxed);
            return Err(error);
        }
    }
    Ok(())
}

struct RotatingLog {
    dir: PathBuf,
    instance: String,
    generation: u64,
    file: Option<File>,
    used: usize,
    cap: usize,
    keep: usize,
}

impl RotatingLog {
    fn new(dir: PathBuf, cap: usize, keep: usize) -> Self {
        static INSTANCE: AtomicU64 = AtomicU64::new(0);
        Self {
            dir,
            instance: format!(
                "{}-{}-{}",
                now().as_nanos(),
                std::process::id(),
                INSTANCE.fetch_add(1, Relaxed)
            ),
            generation: 0,
            file: None,
            used: 0,
            cap,
            keep,
        }
    }

    fn line(&mut self, line: &str) -> io::Result<()> {
        if line.len() > self.cap {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "diagnostic line exceeds file limit",
            ));
        }
        if self.file.is_none() || self.used > self.cap - line.len() {
            self.rotate()?;
        }
        self.file
            .as_mut()
            .expect("rotation opens a file")
            .write_all(line.as_bytes())?;
        self.used += line.len();
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        // Release the previous generation before pruning it. The worker, never
        // the event loop, serializes rotation with other Plonk instances.
        self.file = None;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&self.dir)?;
        let guard = private_options()
            .read(true)
            .write(true)
            .create(true)
            .open(self.dir.join(".rotation-lock"))?;
        try_within(&guard)?;
        prune(&self.dir, self.keep.saturating_sub(1))?;
        let name = format!("plonk-{}-{}.jsonl", self.instance, self.generation);
        let file = private_options()
            .write(true)
            .create_new(true)
            .open(self.dir.join(name))?;
        file.try_lock().map_err(io::Error::from)?;
        self.file = Some(file);
        self.generation += 1;
        self.used = 0;
        Ok(())
    }
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn try_within(file: &File) -> io::Result<()> {
    for _ in 0..20 {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(5)),
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "diagnostic rotation busy",
    ))
}

fn log_name(path: &Path) -> Option<[u128; 4]> {
    if path.extension()?.to_str()? != "jsonl" {
        return None;
    }
    let mut pieces = path
        .file_stem()?
        .to_str()?
        .strip_prefix("plonk-")?
        .split('-');
    let fields = [
        pieces.next()?.parse().ok()?,
        pieces.next()?.parse().ok()?,
        pieces.next()?.parse().ok()?,
        pieces.next()?.parse().ok()?,
    ];
    pieces.next().is_none().then_some(fields)
}

fn prune(dir: &Path, keep: usize) -> io::Result<()> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            let path = entry.path();
            if let Some(id) = log_name(&path) {
                files.push((entry.metadata()?.modified().ok(), id, path));
            }
        }
    }
    let mut remaining = files.len();
    files.sort_unstable();
    for (_, _, path) in files {
        if remaining <= keep {
            return Ok(());
        }
        let file = File::open(&path)?;
        match file.try_lock() {
            Ok(()) => {
                fs::remove_file(path)?;
                remaining -= 1;
            }
            Err(TryLockError::WouldBlock) => continue,
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
    if remaining > keep {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "all diagnostic files are busy",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "plonk-diagnostics-{}-{}",
                std::process::id(),
                now().as_nanos()
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn fields_are_typed_and_missing_fields_stay_absent() {
        assert_eq!(
            Event::new(Operation::SceneSave, Outcome::Ok)
                .operation_id(9).elapsed(Duration::from_micros(123)).bytes(456).bodies(8).triangles(17).json(42),
            "{\"schema\":1,\"time_ms\":42,\"operation\":\"scene_save\",\"outcome\":\"ok\",\"elapsed_us\":123,\"operation_id\":9,\"bytes\":456,\"bodies\":8,\"triangles\":17}\n",
        );
        let timeout = Event::new(Operation::Surface, Outcome::Timeout).json(123);
        assert!(!timeout.contains("operation_id"));
        assert!(!timeout.contains("path"));
        assert!(!timeout.contains("message"));
    }

    #[test]
    fn rotation_caps_bytes_and_leaves_unrelated_files() {
        let temp = Temp::new();
        fs::write(temp.0.join("untouched.jsonl"), "other").unwrap();
        let mut log = RotatingLog::new(temp.0.clone(), 5, 3);
        for _ in 0..10 {
            log.line("1234\n").unwrap();
        }
        assert!(log.line("12345\n").is_err());
        let files: Vec<_> = fs::read_dir(&temp.0)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| log_name(path).is_some())
            .collect();
        assert_eq!(files.len(), 3);
        assert!(files
            .iter()
            .all(|path| fs::read(path).unwrap() == b"1234\n"));
        assert_eq!(
            fs::read_to_string(temp.0.join("untouched.jsonl")).unwrap(),
            "other"
        );
    }

    #[test]
    fn rotation_does_not_delete_another_active_file() {
        let temp = Temp::new();
        let mut first = RotatingLog::new(temp.0.clone(), 5, 2);
        let mut second = RotatingLog::new(temp.0.clone(), 5, 2);
        first.line("1111\n").unwrap();
        second.line("2222\n").unwrap();
        second.line("3333\n").unwrap();
        let logs: Vec<_> = fs::read_dir(&temp.0)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| log_name(path).is_some())
            .map(|path| fs::read_to_string(path).unwrap())
            .collect();
        assert!(logs.contains(&"1111\n".into()));
        assert!(logs.contains(&"3333\n".into()));
        assert_eq!(logs.len(), 2);
    }

    #[test]
    fn flush_waits_for_previous_records() {
        let temp = Temp::new();
        let diagnostics = Diagnostics::new(temp.0.clone());
        diagnostics.record(Event::new(Operation::SceneOpen, Outcome::Ok));
        assert!(diagnostics.flush_for(Duration::from_secs(2)));
        let output = fs::read_dir(&temp.0)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| log_name(path).is_some())
            .map(fs::read_to_string)
            .unwrap()
            .unwrap();
        assert!(output.contains("\"operation\":\"scene_open\""));
    }

    #[test]
    fn an_io_failure_does_not_stop_the_diagnostics_worker() {
        let temp = Temp::new();
        let path = temp.0.join("diagnostics");
        fs::write(&path, b"temporarily not a directory").unwrap();
        let diagnostics = Diagnostics::new(path.clone());
        diagnostics.record(Event::new(Operation::Frame, Outcome::Ok));
        assert!(!diagnostics.flush_for(Duration::from_secs(2)));
        fs::remove_file(&path).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            diagnostics.record(Event::new(Operation::SceneOpen, Outcome::Ok));
            if diagnostics.flush_for(Duration::from_millis(500)) {
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(25));
        }
        let output = fs::read_dir(path).unwrap().flatten()
            .map(|entry| entry.path()).find(|path| log_name(path).is_some())
            .map(fs::read_to_string).unwrap().unwrap();
        assert!(output.contains("\"outcome\":\"dropped\""));
        assert!(output.contains("\"operation\":\"scene_open\""));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn mac_reports_a_positive_peak_memory_value() {
        assert!(peak_resident_bytes().is_some_and(|bytes| bytes >= 4096));
    }

    #[test]
    fn a_full_queue_drops_without_blocking_and_reports_the_count() {
        let temp = Temp::new();
        let (sender, receiver) = mpsc::sync_channel(1);
        let dropped = Arc::new(AtomicU64::new(0));
        let diagnostics = Diagnostics(Some(Arc::new(Sink {
            sender,
            dropped: dropped.clone(),
            next_id: AtomicU64::new(1),
        })));
        assert_eq!(diagnostics.next_operation_id(), 1);
        assert_eq!(diagnostics.clone().next_operation_id(), 2);
        let event = Event::new(Operation::Frame, Outcome::Ok);
        diagnostics.record(event);
        diagnostics.record(event);
        assert_eq!(dropped.load(Relaxed), 1);
        drop(diagnostics);
        write_events(temp.0.clone(), receiver, &dropped).unwrap();
        let output = fs::read_dir(&temp.0)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| log_name(path).is_some())
            .map(fs::read_to_string)
            .unwrap()
            .unwrap();
        assert_eq!(output.lines().count(), 2);
        assert!(output.contains("\"outcome\":\"dropped\",\"count\":1"));
        assert!(output.contains("\"operation\":\"frame\",\"outcome\":\"ok\""));
    }
}
