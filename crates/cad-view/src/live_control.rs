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
        fs,
        io::{self, Read, Write},
        os::unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
        path::{Path, PathBuf},
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc,
        },
        time::{Duration, Instant},
    };
    use winit::event_loop::EventLoopProxy;

    const IO_TIMEOUT: Duration = Duration::from_secs(3);
    const UI_TIMEOUT: Duration = Duration::from_secs(5);

    /// Held by the queued event, including after a client times out.
    pub(crate) struct Permit(Arc<AtomicBool>);

    impl Drop for Permit {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }

    pub(crate) struct Control {
        path: PathBuf,
        identity: (u64, u64),
        stop: Arc<AtomicBool>,
    }

    impl Drop for Control {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if fs::symlink_metadata(&self.path)
                .is_ok_and(|m| m.file_type().is_socket() && (m.dev(), m.ino()) == self.identity)
            {
                let _ = fs::remove_file(&self.path);
            }
        }
    }

    fn validate_path(path: &Path) -> io::Result<()> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidInput, message);
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(invalid("PLONK_SOCKET must be an absolute socket path"));
        }
        let parent = path
            .parent()
            .ok_or_else(|| invalid("missing socket directory"))?;
        let meta = fs::symlink_metadata(parent)?;
        // SAFETY: geteuid takes no arguments and has no preconditions.
        let uid = unsafe { libc::geteuid() };
        if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o7777 != 0o700 {
            return Err(invalid(
                "socket directory must be owned by this user and have mode 0700",
            ));
        }
        match fs::symlink_metadata(path) {
            Ok(_) => Err(invalid("socket path already exists")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn start(events: EventLoopProxy<AppEvent>) -> io::Result<Option<Control>> {
        let Some(path) = std::env::var_os("PLONK_SOCKET").map(PathBuf::from) else {
            return Ok(None);
        };
        start_at(path, events).map(Some)
    }

    fn start_at(path: PathBuf, events: EventLoopProxy<AppEvent>) -> io::Result<Control> {
        validate_path(&path)?;
        let listener = UnixListener::bind(&path)?;
        let meta = fs::symlink_metadata(&path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let control = Control {
            path,
            identity: (meta.dev(), meta.ino()),
            stop: stop.clone(),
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
                            serve(stream, |event| events.send_event(event).is_ok(), &pending)
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        Err(_) => break,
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
                    let AppEvent::Control(request, sender, _, _permit) = event else {
                        panic!()
                    };
                    sender.send(apply(request, &mut doc).0).unwrap();
                    true
                },
                &pending,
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

    fn serve(
        mut stream: UnixStream,
        dispatch: impl FnOnce(AppEvent) -> bool,
        pending: &Arc<AtomicBool>,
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
                        let deadline = Instant::now() + UI_TIMEOUT;
                        if !dispatch(AppEvent::Control(request, sender, deadline, permit)) {
                            failure(&id, "UI is unavailable")
                        } else {
                            receiver
                                .recv_timeout(UI_TIMEOUT)
                                .unwrap_or_else(|_| failure(&id, "UI timed out"))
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

#[cfg(unix)]
pub(crate) use socket::{start, Permit};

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
