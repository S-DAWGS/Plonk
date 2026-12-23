# Live workspace control

This development build accepts local requests on Unix when launched with
`PLONK_SOCKET`. Launch a separate blank instance for testing. The installed
app and ordinary launches do not listen by default.

From the repository root on macOS, run

```sh
cargo build --release --locked -p cad-view
export PLONK_SOCKET="$(mktemp -d /tmp/plonk.XXXXXXXX)/live.sock"
echo "$PLONK_SOCKET"
target/release/cad-view
```

Pass the printed absolute path to the local client. Only connect trusted
clients. Any process running as your user with access to the socket may edit
the current workspace. Keep the socket inside a private directory (0700).
Use a fresh directory after an abnormal exit.

## Wire format

One UTF-8 JSON line per Unix stream connection, followed by one reply line.
Stay within 64 KiB including the newline. Use a different nonempty string ID of up to 128 bytes per call.

```jsonl
{"id":"1","op":"inspect"}
{"id":"2","op":"add_box","origin":[0,0,0],"size":[10,20,30]}
{"id":"3","op":"undo"}
```

Coordinates and positive dimensions are XYZ triples in millimetres.
A successful call returns the resulting body count. Example replies

```jsonl
{"id":"2","ok":true,"result":{"body_count":1}}
{"id":"3","ok":false,"error":"Nothing to undo"}
```

Undo affects the latest workspace edit, including manual changes. Operations
are independent. Check the document before undoing. If a reply is lost,
inspect the current document before issuing another edit. Never automatically
retry a mutation. The bridge does not save the document.

## Test

Run `python3 scripts/test-live-control.py target/release/cad-view` from a
graphical session. It launches a disposable instance with a temporary HOME,
tests validation, creation and undo, and stops only that instance.
