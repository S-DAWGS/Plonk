# Live workspace control

Plonk can accept requests from other programs on the same Mac. It's off until
you turn it on.

## Turn it on

Press ⌘, type "live control" and tick **Let local tools connect**. Plonk
remembers the choice in `live-control.txt` in its data folder and listens at
the same path every time, however it was opened:

```
~/Library/Application Support/Plonk/live/plonk.sock
```

A "Live control on" sign with a **Turn off** button stays in the window while
it's on. Turning it off stops requests that were still waiting.

Any process running as your user can use the socket to edit the current
workspace, so turn it on only when you need it. Export workspace… leaves the
switch out, so an imported file can't turn it on.

The `live` folder must belong to you with mode 0700. `plonk.lock` in it shows
which Plonk owns the socket. Only one Plonk can listen at a time: a second one
says so and stays off, and doesn't take over by itself when the first closes.
A socket left behind by a crash is cleared the next time live control starts.

## Choose the path yourself

Setting `PLONK_SOCKET` when launching Plonk uses that path for that launch
only, and the saved switch is ignored. This suits a separate test copy:

```sh
cargo build --release --locked -p cad-view
export PLONK_SOCKET="$(mktemp -d /tmp/plonk.XXXXXXXX)/live.sock"
echo "$PLONK_SOCKET"
target/release/cad-view
```

Pass the printed absolute path to the local client. Keep the socket inside a
private directory (0700). Use a fresh directory after an abnormal exit.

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
