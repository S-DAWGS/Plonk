# plonk-mcp

A small local [MCP](https://modelcontextprotocol.io) server that lets an MCP client read and make simple edits to the document open in a **running Plonk app**.

- Transport: **stdio** only, built on the official MCP TypeScript SDK (`@modelcontextprotocol/sdk`).
- Talks to Plonk through a Unix socket: the one Plonk opens when **Live control** is on in its Settings, or the absolute path in `PLONK_SOCKET` if you set it.
- Has three tools and nothing else. It cannot run commands, cannot read or write files, and does not listen on the network.

> **Status:** live smoke test passed on 26 Dec 2026 against a separate copy of the packaged app, on a blank document.

## Tools

| Tool | What it does | Hints |
|---|---|---|
| `plonk_inspect` | Reads a summary of the open document, for example `{"body_count":1}`. | read-only, idempotent |
| `plonk_add_box` | Adds a solid box. `origin` = corner `[x, y, z]`, `size` = lengths `[x, y, z]`, all in **mm**. Every number must be finite and every size must be > 0. | mutation, not idempotent |
| `plonk_undo` | Undoes the **most recent edit in the workspace**. That might be an edit the person made by hand, not one made through these tools. | mutation, destructive, not idempotent |

### Safety rules

- **Mutations are never retried automatically.** One call means exactly one request on one connection.
- If a mutation's reply is lost (timeout, connection closed, malformed reply, wrong id), the tool returns an error saying Plonk *may or may not* have applied it, and tells the caller to run `plonk_inspect` before doing anything else.
- If the request never left (socket missing, not set, unsafe), the error says nothing was sent.
- App errors (`"ok":false`) come back as `Plonk refused <op>: <message>`.
- Before connecting, the server checks that the socket path is absolute, fits in a Unix socket address (≤ 103 bytes), is a socket owned by you, and sits in a directory owned by you that nobody else can write to. This stops another account from planting a fake Plonk.
- stdout carries MCP messages only. All logs go to stderr.

## Setup

Requires Node.js 20 or newer.

```bash
cd tools/plonk-mcp
npm ci
```

### Socket path

Plonk listens only when you turn it on. The simple way:

1. In Plonk, press ⌘, and type "live control".
2. Tick **Let local tools connect**. A "Live control on" sign stays in the window while it's on.

Plonk then always uses the same path, and this server looks there by itself:

```
~/Library/Application Support/Plonk/live/plonk.sock
```

The switch is remembered, so it also works when you open Plonk from the Dock. While it's on, any program running under your account can connect, not only this server. Turn it off when you're done.

To use another path for one launch, set `PLONK_SOCKET` for both Plonk and this server. This suits testing with a separate copy:

```bash
# from the Plonk repo root
export PLONK_SOCKET="$(mktemp -d /tmp/plonk.XXXXXXXX)/live.sock"
echo "$PLONK_SOCKET"          # e.g. /tmp/plonk.u55Hfavd/live.sock
target/release/cad-view
```

With `PLONK_SOCKET`, the directory must be owned by you with mode exactly `0700`, and the socket must not exist yet. Use a fresh directory after Plonk quits abnormally, because a leftover socket there stops the next launch from binding. (With the switch, Plonk clears its own leftover.)

This server also checks the path before connecting. It refuses anything that isn't an absolute path of at most 103 bytes, a socket owned by you, in a directory owned by you that others can't write to.

### Any stdio MCP client

Most clients take a JSON entry like the one below. Use absolute paths. `~` and `$HOME` are usually **not** expanded.

```json
{
  "mcpServers": {
    "plonk": {
      "command": "node",
      "args": ["/ABSOLUTE/PATH/TO/Plonk/tools/plonk-mcp/src/index.js"]
    }
  }
}
```

To use another socket, add `"env": { "PLONK_SOCKET": "/absolute/path/live.sock" }`.

If the client can't find `node`, use the full path from `which node` as `command`.

Optional: `PLONK_TIMEOUT_MS` (100 to 120000, default 10000) sets how long one call waits for connect plus reply.

To try the server by hand, use the MCP Inspector (`npx @modelcontextprotocol/inspector node src/index.js`).

## Wire protocol

One connection per call. The client sends one UTF-8 JSON line and reads one JSON line back. Each line is at most **64 KiB including the newline**. Every request has a new unique string `id` (a UUID), and the reply must echo the same id.

```
→ {"id":"1","op":"inspect"}
→ {"id":"2","op":"add_box","origin":[0,0,0],"size":[10,20,30]}
→ {"id":"3","op":"undo"}
← {"id":"1","ok":true,"result":{"body_count":1}}
← {"id":"1","ok":false,"error":"message"}
```

These replies are treated as malformed: invalid UTF-8 or JSON, a non-object, a missing or mismatched `id`, a non-boolean `ok`, `ok:true` without `result`, `ok:false` without a non-empty `error`, no newline before close, or more than 64 KiB.

## Tests

```bash
npm test
```

A real MCP SDK client starts the server over stdio. The server talks to a fake Plonk on a Unix socket in a private temp directory. The tests cover:

- exact request lines and unique ids
- argument validation (nothing is sent)
- app errors
- each lost-reply case: wrong id, not JSON, not UTF-8, missing `ok`, closed early, more than 64 KiB, timeout. Each checks there was no retry and that the "inspect first" advice appears
- a reply of exactly 64 KiB passes and one byte more fails
- the default path, with live control on and off
- socket config errors: relative, missing, not a socket, too long, unsafe directory
- stdout stays clean
- a stateful round trip

## Live smoke test (opt-in)

Runs **inspect → add_box → inspect → undo → inspect** against the real running Plonk.

1. Launch a separate copy of Plonk with `PLONK_SOCKET` set (see Socket path) and a **new, blank, disposable document**. To be sure it starts blank and can't touch your real data, launch it with a temporary `HOME` (`HOME=$(mktemp -d /tmp/plonk.XXXXXXXX) target/release/cad-view`). Its body count must be 0, or the test stops without changing anything.
2. Don't touch Plonk while it runs: `undo` undoes whatever edit came last.
3. Run:

```bash
cd tools/plonk-mcp
PLONK_LIVE_SMOKE=1 PLONK_SOCKET=/tmp/plonk.XXXXXXXX/live.sock npm run smoke:live
```

It stops at the first surprise and never repeats a mutation. If `add_box` doesn't give exactly one body, it doesn't undo. Without `PLONK_LIVE_SMOKE=1` it refuses to run. `npm test` checks the script's logic against the fake socket only.

## Limitations

- Live testing so far covers only the five-step smoke sequence on a blank document. Not tested live: the error paths (busy UI, the bridge's own 3 s and 5 s timeouts, refused edits during recovery or in Electronics) and lost replies.
- The bridge refuses edits while a recovery prompt is showing or while the Electronics tab is open ("finish recovery or leave Electronics before editing"). That shows up as `Plonk refused add_box: …`.
- `undo` can't target "my last edit". It undoes the latest edit in the workspace, whoever made it. A hand edit made between `add_box` and `undo` would be the one undone.
- Reply results are passed through as Plonk sends them. Only `body_count` is known so far, so there is no output schema.
- No sanity cap on box sizes beyond "finite and > 0". Plonk is expected to reject absurd values.
- macOS/Linux only (Unix sockets).
